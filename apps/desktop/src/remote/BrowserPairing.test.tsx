import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { BrowserPairing } from "./BrowserPairing";
import { browserHasToken, forgetBrowserToken } from "./bridge";

const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1";

function as(agent: string) {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue(agent);
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  forgetBrowserToken();
  history.replaceState(null, "", "/");
});

describe("BrowserPairing", () => {
  it("in Safari on an iPhone, sends the code to the Home Screen copy first, and takes it out of the address", () => {
    as(IPHONE);
    history.replaceState(null, "", "/app/#pair=ABCDEFGHJK");
    render(<BrowserPairing />);
    expect(screen.getByText("Tap Share, then Add to Home Screen.")).toBeTruthy();
    expect(screen.getByText("ABCDE FGHJK")).toBeTruthy();
    expect(window.location.hash).toBe("");
    fireEvent.click(screen.getByText("Use it in Safari instead"));
    expect((screen.getByPlaceholderText("ABCDE FGHJK") as HTMLInputElement).value).toBe("ABCDEFGHJK");
    expect((screen.getByDisplayValue("iPhone") as HTMLInputElement).value).toBe("iPhone");
  });

  it("redeems the code for a token the browser keeps", async () => {
    as("Mozilla/5.0 (X11; Linux x86_64) Chrome/130");
    const fetch = vi.spyOn(window, "fetch").mockResolvedValue(new Response(JSON.stringify({ deviceId: "d1", token: "t".repeat(32), name: "Mac" }), { status: 200 }));
    const replace = vi.fn();
    vi.spyOn(window, "location", "get").mockReturnValue({ ...window.location, pathname: "/app/", hash: "", replace } as Location);
    render(<BrowserPairing />);
    fireEvent.change(screen.getByPlaceholderText("ABCDE FGHJK"), { target: { value: "abcde-fghjk" } });
    fireEvent.click(screen.getByText("Pair"));
    await waitFor(() => expect(replace).toHaveBeenCalledWith("/app/"));
    const [url, init] = fetch.mock.calls[0]!;
    expect(url).toBe("/v1/pair");
    expect(JSON.parse(String(init?.body))).toEqual({ code: "ABCDEFGHJK", deviceName: "Browser" });
    expect(browserHasToken()).toBe(true);
  });

  it("says what the computer answered when it refuses the code", async () => {
    as("Mozilla/5.0 (X11; Linux x86_64) Chrome/130");
    vi.spyOn(window, "fetch").mockResolvedValue(new Response(JSON.stringify({ error: "That code has expired. Show a new one on the Mac." }), { status: 403 }));
    render(<BrowserPairing />);
    fireEvent.change(screen.getByPlaceholderText("ABCDE FGHJK"), { target: { value: "ABCDEFGHJK" } });
    fireEvent.click(screen.getByText("Pair"));
    expect(await screen.findByText("That code has expired. Show a new one on the Mac.")).toBeTruthy();
    expect(browserHasToken()).toBe(false);
  });
});
