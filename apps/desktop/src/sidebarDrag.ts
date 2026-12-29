import { useEffect, useRef, type PointerEvent as ReactPointerEvent } from "react";

/** How far the pointer travels before a press becomes a drag, so a click stays a click. */
const START_DISTANCE = 5;
/** Holding a row this close to the list's edge scrolls it. */
const EDGE = 28;
const EDGE_STEP = 8;

const ROW = "li[data-order-key]";
const NESTED = ".session-nested, .session-worker";

type Block = { key: string; top: number; bottom: number };

/** A row and the lines nested under it, which go where it goes. */
function withNested(row: HTMLElement): HTMLElement[] {
  const lines = [row];
  let next = row.nextElementSibling;
  while (next instanceof HTMLElement && next.matches(NESTED)) {
    lines.push(next);
    next = next.nextElementSibling;
  }
  return lines;
}

const bottomOf = (row: HTMLElement) => (withNested(row).at(-1) ?? row).getBoundingClientRect().bottom;

/** The rows of one list, each reaching down over what is nested under it. */
function blocksOf(body: HTMLElement, scope: string): Block[] {
  const blocks: Block[] = [];
  for (const row of body.querySelectorAll<HTMLElement>(ROW)) {
    if (row.dataset.orderScope !== scope) continue;
    const key = row.dataset.orderKey as string;
    const { top } = row.getBoundingClientRect();
    const bottom = bottomOf(row);
    const previous = blocks.at(-1);
    if (previous?.key === key) previous.bottom = bottom;
    else blocks.push({ key, top, bottom });
  }
  return blocks;
}

/**
 * Drag a row to a new place in its own list. Goes on the scrolling element that
 * holds the lists; a row takes part by carrying `data-order-scope` (its list)
 * and `data-order-key`. `onDrop` gets the row it now sits before, or null for
 * the end.
 *
 * Pointer events, not HTML drag and drop: the webview keeps the latter for
 * files. The drag draws straight on the DOM, so the sidebar does not render on
 * every pointer move. Touch is left to scrolling.
 */
export function useRowDrag(onDrop: (scope: string, key: string, before: string | null) => void) {
  const drop = useRef(onDrop);
  useEffect(() => {
    drop.current = onDrop;
  });
  const stop = useRef<(() => void) | null>(null);
  useEffect(() => () => stop.current?.(), []);

  return (event: ReactPointerEvent<HTMLElement>) => {
    if (event.button !== 0 || event.ctrlKey || event.pointerType === "touch") return;
    const row = (event.target as Element).closest<HTMLElement>(ROW);
    if (!row) return;
    const body = event.currentTarget;
    const scope = row.dataset.orderScope as string;
    const key = row.dataset.orderKey as string;
    const startY = event.clientY;
    const startScroll = body.scrollTop;
    let y = startY;
    let line: HTMLElement | null = null;
    let frame = 0;
    let moving: HTMLElement[] = [];
    /** Where the row would land; undefined while that is where it already is. */
    let before: string | null | undefined;

    const shift = (transform: string) => {
      for (const element of moving) element.style.transform = transform;
    };
    const draw = () => {
      // Measured where the lines really are, not where the drag shows them.
      shift("");
      const blocks = blocksOf(body, scope);
      const from = blocks.findIndex((block) => block.key === key);
      const first = blocks[0];
      const last = blocks.at(-1);
      before = undefined;
      if (!line || !first || !last || from < 0) return;
      const rect = row.getBoundingClientRect();
      const wanted = y - startY + body.scrollTop - startScroll;
      const offset = Math.max(first.top - rect.top, Math.min(wanted, last.bottom - bottomOf(row)));
      shift(`translateY(${offset}px)`);

      const slot = blocks.findIndex((block) => y < (block.top + block.bottom) / 2);
      const to = slot < 0 ? blocks.length : slot;
      line.hidden = to === from || to === from + 1;
      if (line.hidden) return;
      const next = blocks[to];
      before = next?.key ?? null;
      const view = body.getBoundingClientRect();
      const at = next?.top ?? last.bottom;
      line.style.top = `${Math.max(view.top, Math.min(at, view.bottom)) - 1}px`;
      line.style.left = `${rect.left}px`;
      line.style.width = `${rect.width}px`;
    };
    const scroll = () => {
      const view = body.getBoundingClientRect();
      const step = y < view.top + EDGE ? -EDGE_STEP : y > view.bottom - EDGE ? EDGE_STEP : 0;
      const was = body.scrollTop;
      if (step) body.scrollTop += step;
      if (body.scrollTop !== was) draw();
      frame = requestAnimationFrame(scroll);
    };
    const start = () => {
      line = document.createElement("div");
      line.className = "session-drop-line";
      document.body.append(line);
      document.body.classList.add("dragging-session");
      moving = withNested(row);
      for (const element of moving) element.dataset.dragging = "";
      window.getSelection()?.removeAllRanges();
      frame = requestAnimationFrame(scroll);
    };
    /** Puts the row back; what happens to the order is the caller's business. */
    const settle = () => {
      cancelAnimationFrame(frame);
      line?.remove();
      shift("");
      for (const element of moving) delete element.dataset.dragging;
      document.body.classList.remove("dragging-session");
    };
    const end = () => {
      settle();
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", end);
      window.removeEventListener("keydown", onKey, true);
      stop.current = null;
    };
    const move = (next: PointerEvent) => {
      // The release was missed, for instance over another window.
      if (next.buttons === 0) return end();
      y = next.clientY;
      if (!line && Math.abs(y - startY) < START_DISTANCE) return;
      if (!line) start();
      draw();
    };
    const up = () => {
      const landed = before;
      const dragged = line !== null;
      end();
      if (!dragged) return;
      // The release would otherwise open the conversation it lands on.
      const swallow = (click: MouseEvent) => {
        click.preventDefault();
        click.stopPropagation();
      };
      window.addEventListener("click", swallow, { capture: true, once: true });
      setTimeout(() => window.removeEventListener("click", swallow, true));
      if (landed !== undefined) drop.current(scope, key, landed);
    };
    const onKey = (pressed: KeyboardEvent) => {
      if (pressed.key !== "Escape" || !line) return;
      // Escape also interrupts a running agent; here it only drops the drag.
      pressed.preventDefault();
      pressed.stopPropagation();
      settle();
      before = undefined;
      window.removeEventListener("pointermove", move);
    };

    stop.current?.();
    stop.current = end;
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", end);
    window.addEventListener("keydown", onKey, true);
  };
}
