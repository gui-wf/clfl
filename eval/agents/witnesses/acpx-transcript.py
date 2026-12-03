"""Render an acpx `--format json` event stream (ACP JSON-RPC lines) as a readable transcript:
the prompt, the agent's messages, and each tool call with its command and output.
  python3 acpx-transcript.py <events.jsonl>
The last section, FINAL ANSWER, is the agent's last message, which the grader reads."""
import json, sys

out, msg, calls, last_msgs = [], [], {}, []


def flush():
    if msg:
        t = "".join(msg).strip()
        if t:
            out.append("AGENT: " + t)
            last_msgs.append(t)
        msg.clear()


def text(c):
    if isinstance(c, list):
        return "\n".join(text(x) for x in c)
    if isinstance(c, dict):
        if "text" in c:
            return c["text"]
        if "content" in c:
            return text(c["content"])
    return "" if c is None else str(c)


for line in open(sys.argv[1]):
    try:
        e = json.loads(line)
    except ValueError:
        continue
    m = e.get("method")
    if m == "session/prompt":
        out.append("PROMPT: " + text(e["params"].get("prompt")).strip())
    elif m == "session/update":
        u = e["params"]["update"]
        k = u.get("sessionUpdate")
        if k == "agent_message_chunk":
            msg.append(text(u.get("content")))
        elif k in ("tool_call", "tool_call_update"):
            flush()
            i = u.get("toolCallId")
            c = calls.setdefault(i, {"title": None, "input": None, "output": None, "status": None})
            c["title"] = u.get("title") or c["title"]
            c["input"] = u.get("rawInput") or c["input"]
            if u.get("content"):
                c["output"] = text(u["content"])
            if u.get("rawOutput") is not None and not c["output"]:
                c["output"] = text(u["rawOutput"])
            c["status"] = u.get("status") or c["status"]
            if c["status"] in ("completed", "failed"):
                inp = c["input"] or {}
                cmd = inp.get("command") if isinstance(inp, dict) else None
                out.append(f"TOOL {c['title']} [{c['status']}]" + (f"\n$ {cmd}" if cmd else f"\n{json.dumps(inp)}"))
                if c["output"]:
                    out.append("  " + c["output"].strip().replace("\n", "\n  "))
                c["status"] = "shown"
    elif "error" in e and e.get("id") is not None:
        flush()
        out.append("ERROR: " + json.dumps(e["error"]))
flush()
print("\n\n".join(out))
print("\n==== FINAL ANSWER ====")
print(last_msgs[-1] if last_msgs else "(none)")
