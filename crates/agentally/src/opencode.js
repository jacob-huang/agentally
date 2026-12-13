// agentally: written by `agentally hooks install opencode`; `agentally hooks uninstall opencode` removes it.
// Reports this opencode's sessions to agentallyd for the AU05 keypad's LEDs.
// Rewritten by every install: edit the daemon's [hooks.opencode] table instead.
import { spawn } from "node:child_process";

const AGENTALLY = "__AGENTALLY__";

// Shared by every instance opencode makes of this plugin.
const children = new Set(); // subagent sessions: not reported
const dirs = new Map(); // session -> its folder
const forms = new Map(); // opencode 2 question form -> its session
const outcome = new Map(); // opencode 1: how the running turn failed
const last = new Map(); // session -> the last event sent, to send each once
const seen = new Set(); // opencode 2 event ids already handled
// opencode 2 runs plugins in a service shared by its terminals: its
// environment, and its Orca terminal, are those of whichever started it.
let env = process.env;

// Resolves when agentally has the event, or after 500 ms.
function send(session, event, detail, dir) {
  if (!session || children.has(session)) return Promise.resolve();
  const key = detail ? `${event}:${detail}` : event;
  if (last.get(session) === key) return Promise.resolve();
  last.set(session, key);
  if (dir && !dirs.has(session)) dirs.set(session, dir);
  const payload = JSON.stringify({ hook_event_name: event, session_id: session, cwd: dirs.get(session), detail });
  if (event === "session_end") {
    last.delete(session);
    dirs.delete(session);
    outcome.delete(session);
  }
  return new Promise((done) => {
    try {
      const child = spawn(AGENTALLY, ["hook", "opencode"], { stdio: ["pipe", "ignore", "ignore"], env });
      const timer = setTimeout(done, 500);
      const finish = () => {
        clearTimeout(timer);
        done();
      };
      child.on("error", finish);
      child.on("close", finish);
      child.stdin.on("error", () => {});
      child.stdin.end(payload);
      child.unref();
    } catch {
      done();
    }
  });
}

// opencode is closing: its sessions in this folder end.
function endAll(dir) {
  const mine = [...dirs].filter(([, d]) => !dir || d === dir).map(([s]) => s);
  return Promise.all(mine.map((s) => send(s, "session_end")));
}

function turnEnd(session, dir) {
  // opencode 1 reports idle twice (session.status and session.idle).
  if (!session || last.get(session)?.startsWith("turn_end")) return;
  const how = outcome.get(session) ?? "completed";
  outcome.delete(session);
  send(session, "turn_end", how, dir);
}

// opencode 1: { type, properties }.
function v1(event, dir) {
  const p = event?.properties ?? {};
  switch (event?.type) {
    case "session.created": {
      const info = p.info ?? {};
      if (info.parentID) return void children.add(info.id);
      return send(info.id, "session_start", undefined, info.directory ?? dir);
    }
    case "session.deleted":
      return send(p.info?.id, "session_end", undefined, dir);
    case "session.status": {
      const t = p.status?.type;
      if (t === "busy" || t === "retry") {
        outcome.delete(p.sessionID);
        return send(p.sessionID, "turn_start", undefined, dir);
      }
      if (t === "idle") return turnEnd(p.sessionID, dir);
      return;
    }
    case "session.idle":
      return turnEnd(p.sessionID, dir);
    case "session.error":
      // Comes before idle; Esc is a MessageAbortedError.
      if (p.sessionID) outcome.set(p.sessionID, p.error?.name === "MessageAbortedError" ? "aborted" : "error");
      return;
    case "permission.asked":
    case "permission.updated":
    case "permission.v2.asked":
    case "question.asked":
    case "question.v2.asked":
      return send(p.sessionID, "ask", undefined, dir);
    case "permission.replied":
    case "permission.v2.replied":
    case "question.replied":
    case "question.rejected":
    case "question.v2.replied":
    case "question.v2.rejected":
      return send(p.sessionID, "answer", undefined, dir);
  }
}

// opencode 2: { type, data }.
function v2(type, d, dir) {
  switch (type) {
    case "session.created":
      if (d.parentID) return void children.add(d.sessionID);
      return send(d.sessionID, "session_start", undefined, d.location?.directory ?? dir);
    case "session.deleted":
      return send(d.sessionID, "session_end", undefined, dir);
    case "session.execution.started":
      return send(d.sessionID, "turn_start", undefined, dir);
    case "session.execution.succeeded":
      return send(d.sessionID, "turn_end", "completed", dir);
    case "session.execution.failed":
      return send(d.sessionID, "turn_end", "error", dir);
    case "session.execution.interrupted":
      // superseded: the next turn starts at once.
      if (d.reason === "superseded") return;
      if (d.reason === "shutdown") return send(d.sessionID, "session_end", undefined, dir);
      return send(d.sessionID, "turn_end", "aborted", dir);
    case "permission.asked":
      return send(d.sessionID, "ask", undefined, dir);
    case "permission.replied":
      return send(d.sessionID, "answer", undefined, dir);
    case "form.created": {
      const f = d.form ?? {};
      if (f.id && f.sessionID) forms.set(f.id, f.sessionID);
      return send(f.sessionID, "ask", undefined, dir);
    }
    case "form.replied":
    case "form.cancelled": {
      const session = d.sessionID ?? forms.get(d.id);
      forms.delete(d.id);
      return send(session, "answer", undefined, dir);
    }
  }
}

async function server(ctx) {
  const dir = ctx?.directory;
  return {
    event: async ({ event }) => {
      try {
        v1(event, dir);
      } catch {}
    },
    dispose: () => endAll(dir),
  };
}

async function setup(ctx) {
  // Also called for the terminal UI, which has no event stream.
  if (typeof ctx?.event?.subscribe !== "function") return () => {};
  env = { ...process.env };
  delete env.ORCA_TERMINAL_HANDLE;
  delete env.ORCA_CLI_COMMAND;
  const dir = ctx.location?.directory;
  const controller = new AbortController();
  (async () => {
    for await (const e of ctx.event.subscribe({ signal: controller.signal })) {
      try {
        if (e?.id) {
          if (seen.has(e.id)) continue;
          seen.add(e.id);
          if (seen.size > 512) seen.delete(seen.values().next().value);
        }
        v2(e?.type, e?.data ?? {}, dir);
      } catch {}
    }
  })().catch(() => {});
  return () => {
    controller.abort();
    return endAll();
  };
}

// opencode 2 reads the default export's id and setup(); opencode 1 from
// 1.18.29 its server(). Older opencode 1 calls every export as a function
// and stops at this object: `agentally hooks install` refuses it.
export default { id: "agentally", server, setup };
