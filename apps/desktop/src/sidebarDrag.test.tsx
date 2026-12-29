/** Dragging conversations to a new place in the sidebar. */
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { SessionRecord, WorkspaceRecord } from "@thingmaker/contracts";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(async () => null), Channel: class {} }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => undefined) }));

import { Sidebar } from "./components/Sidebar";
import { useStore } from "./store";

const ROW_HEIGHT = 20;
const initial = useStore.getState();
const openSession = vi.fn(async () => undefined);

const workspace = (id: string): WorkspaceRecord => ({ id, environmentId: "e", canonicalRoot: `/w/${id}`, displayPath: `/w/${id}`, workspaceHash: id, trustState: "trusted_local", createdAt: 0 });
const record = (workspaceId: string, name: string, createdAt: number, extra: Partial<SessionRecord> = {}) =>
  ({ id: `row-${name}`, workspaceId, agentSessionId: name, origin: "desktop", archiveState: "active", pinned: false, provider: "claude", createdAt, titleOverlay: name, ...extra }) as SessionRecord;
const inspection = (item: WorkspaceRecord) => ({ identity: { canonicalRoot: item.canonicalRoot, displayPath: item.displayPath }, record: item, sources: [], trustStale: false, trustDigest: "d" }) as never;

function seed(records: Record<string, SessionRecord[]>, quick: string[] = []) {
  const workspaces = Object.keys(records).map(workspace);
  useStore.setState({
    workspaces,
    records,
    inspections: Object.fromEntries(workspaces.map((item) => [item.id, inspection(item)])),
    quickChats: quick.map((workspaceId, index) => ({ workspaceId, temporary: false, createdAt: 100 - index })),
    sessions: {},
    sessionOrder: [],
    openSession,
  });
}

const titles = () => Array.from(document.querySelectorAll(".session-row .sidebar-title"), (title) => title.textContent);
const row = (name: string) => screen.getByText(name).closest("li") as HTMLElement;
const middle = (name: string) => row(name).getBoundingClientRect().top + ROW_HEIGHT / 2;

/** Presses `name` and moves the pointer to `y`, without letting go. */
function lift(name: string, y: number, init: object = {}) {
  const button = screen.getByText(name).closest("button") as HTMLElement;
  fireEvent.pointerDown(button, { button: 0, buttons: 1, clientY: middle(name), ...init });
  fireEvent.pointerMove(window, { buttons: 1, clientY: y });
  return button;
}
function release(button: HTMLElement) {
  fireEvent.pointerUp(window);
  fireEvent.click(button);
}

beforeEach(() => {
  // jsdom lays nothing out: stack every sidebar line at a fixed height.
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    const index = Array.from(document.querySelectorAll(".session-li")).indexOf(this);
    return index < 0 ? new DOMRect(0, 0, 200, 1000) : new DOMRect(0, 100 + index * ROW_HEIGHT, 200, ROW_HEIGHT);
  });
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  openSession.mockClear();
  localStorage.removeItem("thingmaker.sidebar.sessionOrders");
  useStore.setState(initial, true);
});

it("moves a conversation down, up and to the end, does not open it, and remembers the order", () => {
  seed({ p: [record("p", "A", 4), record("p", "B", 3), record("p", "C", 2), record("p", "D", 1)] });
  const sidebar = render(<Sidebar />);
  expect(titles()).toEqual(["A", "B", "C", "D"]);

  const button = lift("A", middle("B") + 4);
  expect(document.querySelector(".session-drop-line")).toBeTruthy();
  release(button);
  expect(titles()).toEqual(["B", "A", "C", "D"]);
  expect(document.querySelector(".session-drop-line")).toBeNull();

  release(lift("D", middle("B") - 4));
  expect(titles()).toEqual(["D", "B", "A", "C"]);
  release(lift("D", 900));
  expect(titles()).toEqual(["B", "A", "C", "D"]);
  expect(openSession).not.toHaveBeenCalled();

  sidebar.unmount();
  render(<Sidebar />);
  expect(titles()).toEqual(["B", "A", "C", "D"]);
});

it("still opens a conversation on a click that wobbles, and leaves touch to scrolling", () => {
  seed({ p: [record("p", "A", 2), record("p", "B", 1)] });
  render(<Sidebar />);
  release(lift("A", middle("A") + 3));
  expect(openSession).toHaveBeenCalledTimes(1);
  release(lift("A", 900, { pointerType: "touch" }));
  expect(titles()).toEqual(["A", "B"]);
  expect(openSession).toHaveBeenCalledTimes(2);
});

it("drops the drag on Escape without passing the key on or opening the row", () => {
  seed({ p: [record("p", "A", 2), record("p", "B", 1)] });
  render(<Sidebar />);
  const button = lift("A", 900);
  const heard = vi.fn();
  window.addEventListener("keydown", heard);
  fireEvent.keyDown(document.body, { key: "Escape" });
  window.removeEventListener("keydown", heard);
  release(button);
  expect(heard).not.toHaveBeenCalled();
  expect(titles()).toEqual(["A", "B"]);
  expect(openSession).not.toHaveBeenCalled();
});

it("keeps a conversation in its own project and its forks under it", () => {
  seed({
    p: [record("p", "A", 3), record("p", "A fork", 2, { origin: "fork", parentSessionId: "row-A" }), record("p", "B", 1)],
    q: [record("q", "Other", 1)],
  });
  render(<Sidebar />);
  expect(titles()).toEqual(["A", "A fork", "B", "Other"]);
  release(lift("A", 900));
  expect(titles()).toEqual(["B", "A", "A fork", "Other"]);
  release(lift("A fork", 0));
  expect(titles()).toEqual(["B", "A", "A fork", "Other"]);
});

it("rearranges pinned conversations across projects", () => {
  seed({ p: [record("p", "A", 1, { pinned: true })], q: [record("q", "B", 1, { pinned: true })] });
  render(<Sidebar />);
  release(lift("A", middle("B") + 4));
  expect(titles()).toEqual(["B", "A"]);
});

it("rearranges quick chats, by dragging or from the menu, and lists a new one first", () => {
  const chats = { q1: [record("q1", "One", 3)], q2: [], q3: [record("q3", "Three", 1)] };
  seed(chats, ["q1", "q2", "q3"]);
  render(<Sidebar />);
  expect(titles()).toEqual(["One", "New chat", "Three"]);
  release(lift("New chat", middle("Three") + 4));
  expect(titles()).toEqual(["One", "Three", "New chat"]);

  fireEvent.contextMenu(row("One"));
  fireEvent.click(screen.getByRole("menuitem", { name: "Move down" }));
  expect(titles()).toEqual(["Three", "One", "New chat"]);

  cleanup();
  seed({ ...chats, q0: [record("q0", "Newest", 9)] }, ["q0", "q1", "q2", "q3"]);
  render(<Sidebar />);
  expect(titles()).toEqual(["Newest", "Three", "One", "New chat"]);
});
