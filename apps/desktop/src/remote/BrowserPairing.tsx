/**
 * The phone screens in a browser that has not paired yet: an iPhone's
 * Safari, or the copy added to its Home Screen. It redeems the code shown in
 * Settings → Phone on the computer for this browser's own token, which the
 * computer lists and can revoke like any phone's.
 *
 * The Camera opens `…/app/#pair=CODE` from the second QR on the computer. In
 * Safari on an iPhone the code is not redeemed at once: a Home Screen copy
 * keeps its own storage, separate from Safari's, so pairing Safari would leave
 * the Home Screen copy unpaired. It says so and lets the person choose.
 */
import { useEffect, useState, type FormEvent } from "react";
import { keepBrowserToken } from "./bridge";
import { t } from "../i18n";

/** The code from `#pair=` in the address, taken out of the address. */
function codeFromAddress(): string {
  const code = /pair=([A-Za-z0-9]{6,})/.exec(window.location.hash)?.[1] ?? "";
  if (code) history.replaceState(null, "", window.location.pathname);
  return code.toUpperCase();
}

const isIpad = () => /iPad/.test(navigator.userAgent) || (navigator.userAgent.includes("Macintosh") && navigator.maxTouchPoints > 1);
const isIos = () => isIpad() || /iPhone|iPod/.test(navigator.userAgent);

function onHomeScreen(): boolean {
  return (navigator as Navigator & { standalone?: boolean }).standalone === true || window.matchMedia?.("(display-mode: standalone)").matches === true;
}

/** What the computer lists this browser as, until the person renames it. */
function defaultName(): string {
  if (isIpad()) return "iPad";
  if (/iPhone|iPod/.test(navigator.userAgent)) return "iPhone";
  if (/Android/.test(navigator.userAgent)) return t("Android browser");
  return t("Browser");
}

/** Spaces and dashes typed or pasted with the code do not count. */
const clean = (code: string) => code.replace(/[\s-]/g, "").toUpperCase();

export function BrowserPairing() {
  const [code, setCode] = useState(codeFromAddress);
  const [name, setName] = useState(defaultName);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // In Safari on an iPhone, the Home Screen copy is the one worth pairing.
  const [showForm, setShowForm] = useState(() => !(isIos() && !onHomeScreen()));
  // A pairing link opened while this page was already showing.
  useEffect(() => {
    const arrived = () => {
      const next = codeFromAddress();
      if (next) setCode(next);
    };
    window.addEventListener("hashchange", arrived);
    return () => window.removeEventListener("hashchange", arrived);
  }, []);

  async function pair(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const response = await fetch("/v1/pair", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ code: clean(code), deviceName: name.trim() || defaultName() }),
        credentials: "same-origin",
      });
      const answer = (await response.json().catch(() => null)) as { token?: string; error?: string } | null;
      if (response.ok && answer?.token) {
        if (!keepBrowserToken(answer.token)) {
          setError(t("This browser won't keep the pairing (a private window?). Open it in a normal window and pair again."));
          return;
        }
        window.location.replace(window.location.pathname);
        return;
      }
      if (response.status === 503) setError(t("The relay is up, but ThingMaker on the computer is not connected to it."));
      else setError(answer?.error ?? t("The computer refused the code ({status}).", { status: response.status }));
    } catch {
      // A redirect to a sign-in page lands here too: the browser blocks it.
      setError(t("Can't reach the computer at this address. If Cloudflare Access protects it, reload this page and sign in first."));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="welcome browser-pairing">
      <div className="welcome-card">
        <img className="welcome-brand-icon" src={`${import.meta.env.BASE_URL}thingmaker-icon.png`} alt="" draggable={false} />
        <h1>ThingMaker</h1>
        {!showForm ? (
          <>
            <p>{t("To keep ThingMaker on your Home Screen, add it there first, then pair the copy you open from there.")}</p>
            <ol className="browser-pairing-steps">
              <li>{t("Tap Share, then Add to Home Screen.")}</li>
              <li>{t("Open ThingMaker from the Home Screen.")}</li>
              <li>{code ? t("Type this code there:") : t("Type the code shown in Settings → Phone on the computer.")}</li>
            </ol>
            {code && <p className="mono phone-code">{code.replace(/(.{5})/, "$1 ")}</p>}
            <button className="button" onClick={() => setShowForm(true)} type="button">
              {t("Use it in Safari instead")}
            </button>
          </>
        ) : (
          <form className="browser-pairing-form" onSubmit={(event) => void pair(event)}>
            <p className="muted">{t("Pair this browser with the computer. In ThingMaker there, open Settings → Phone, press Pair a phone, and type the code it shows.")}</p>
            <label>
              <span className="small">{t("Code")}</span>
              <input
                autoCapitalize="characters"
                autoComplete="one-time-code"
                autoCorrect="off"
                className="input mono"
                onChange={(event) => setCode(event.target.value)}
                placeholder="ABCDE FGHJK"
                spellCheck={false}
                value={code}
              />
            </label>
            <label>
              <span className="small">{t("Name on the computer")}</span>
              <input className="input" onChange={(event) => setName(event.target.value)} value={name} />
            </label>
            {error && <p className="banner banner-error">{error}</p>}
            <button className="button button-primary" disabled={busy || clean(code).length < 6} type="submit">
              {busy ? t("Pairing…") : t("Pair")}
            </button>
          </form>
        )}
      </div>
    </div>
  );
}
