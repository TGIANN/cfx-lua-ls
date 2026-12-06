"""Writes crates/ide/data/native_facts.txt: facts about GTA V and CFX natives from
the data docs.fivem.net shows (https://static.cfx.re/natives/natives.json and
natives_cfx.json).

    python -I tools/gen_native_facts.py [folder holding the two json files]

Without a folder the files are downloaded. Lua names are made as FiveM's own
codegen makes them (citizenfx/fivem ext/natives/codegen_out_lua.lua,
printFunctionName), which defines every alias as a global next to the name:

    renamed <old Lua name> <Lua name>    an alias (old name or hash) of a native
    enhanced <Lua name> <apiset>         "only works in FiveM for GTAV Enhanced";
                                         apiset client, server or shared (a server
                                         one may share its name with a GTA V client
                                         native that works everywhere)
    enhanced-server <Lua name>           a client native that FiveM for GTAV
                                         Enhanced also has on the server
    handle <Lua name> <side> <return> <param>...
                                         on side client or server, the entity or
                                         other handle kind (Ped, Vehicle, Object,
                                         Entity, Player, Cam, Blip, Pickup) of
                                         the return and of each parameter Lua
                                         passes, `-` for none. On the server a
                                         player is a source (not kept) and the
                                         CFX natives write any entity `Object`
                                         (kept as Entity)
"""

import json
import re
import sys
import urllib.request
from pathlib import Path

BASE = "https://static.cfx.re/natives/"
OUT = Path(__file__).resolve().parent.parent / "crates" / "ide" / "data" / "native_facts.txt"


def load(folder, name):
    if folder:
        return json.loads((Path(folder) / name).read_text(encoding="utf-8"))
    with urllib.request.urlopen(BASE + name) as r:
        return json.loads(r.read().decode("utf-8"))


HANDLES = {"Ped", "Vehicle", "Object", "Entity", "Player", "Cam", "Blip", "Pickup"}


def is_pointer(t):
    """As tools/gen_natives.py: an out pointer, not a string."""
    return t.endswith("*") and t not in ("char*", "const char*")


def handles(n, side):
    """The handle kinds of a native's return and of the parameters Lua passes
    (tools/gen_natives.py drops out pointers unless there is one, last, passed
    in as its value)."""
    params = n.get("params") or []
    pointers = [p for p in params if is_pointer(p["type"])]
    single = len(pointers) == 1 and params and is_pointer(params[-1]["type"])
    args = [p for p in params if not is_pointer(p["type"]) or single]

    def kind(t):
        t = t.rstrip("*") if single else t
        if side == "server":
            if t == "Player":
                return "-"
            if t == "Object":
                return "Entity"
        return t if t in HANDLES else "-"

    kinds = [kind(n.get("results") or "")] + [kind(p["type"]) for p in args]
    return kinds if any(k != "-" for k in kinds) else None


def lua_name(name):
    """codegen_out_lua.lua: lower, `0x` -> `n_0x`, `_x` -> `X`, first letter upper."""
    s = name.lower().replace("0x", "n_0x")
    s = re.sub(r"_([A-Za-z])", lambda m: m.group(1).upper(), s)
    return re.sub(r"([A-Za-z])(.+)", lambda m: m.group(1).upper() + m.group(2), s, count=1)


def main():
    folder = sys.argv[1] if len(sys.argv) > 1 else None
    natives = []
    for file in ("natives.json", "natives_cfx.json"):
        for ns in load(folder, file).values():
            for n in ns.values():
                # CFX natives of other games (RedM, LibertyM).
                if n.get("game") in ("rdr3", "ny"):
                    continue
                if n.get("name"):
                    natives.append(n)
    names = {lua_name(n["name"]) for n in natives}
    renamed, enhanced, server, handle = {}, {}, set(), {}
    for n in natives:
        new = lua_name(n["name"])
        for alias in n.get("aliases") or []:
            old = lua_name(alias)
            # An alias that is another native's name is that native.
            if old != new and old not in names:
                renamed.setdefault(old, new)
        text = (n.get("description") or "") + "\n" + (n.get("resultsDescription") or "")
        if "only works in FiveM for GTAV Enhanced" in text:
            enhanced[new] = n.get("apiset") or "shared"
        if "In FiveM for GTAV Enhanced, this native is also available on the server" in text:
            server.add(new)
        apiset = n.get("apiset") or "client"
        for side in ("client", "server"):
            if apiset not in (side, "shared"):
                continue
            kinds = handles(n, side)
            # Two natives of one name on a side: the kinds they agree on.
            if kinds:
                have = handle.setdefault((new, side), kinds)
                if have != kinds:
                    both = range(max(len(have), len(kinds)))
                    handle[(new, side)] = [have[i] if i < len(kinds) and i < len(have) and have[i] == kinds[i] else "-" for i in both]
    lines = ["# Generated by tools/gen_native_facts.py from " + BASE + " (the data of docs.fivem.net/natives); do not edit."]
    lines += [f"renamed {o} {n}" for o, n in sorted(renamed.items())]
    lines += [f"enhanced {n} {a}" for n, a in sorted(enhanced.items())]
    lines += [f"enhanced-server {n}" for n in sorted(server)]
    lines += [f"handle {n} {side} {' '.join(k)}" for (n, side), k in sorted(handle.items()) if any(x != "-" for x in k)]
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    print(f"{OUT}: {len(renamed)} renamed, {len(enhanced)} enhanced, {len(server)} enhanced-server, {sum(1 for k in handle.values() if any(x != "-" for x in k))} handle")


if __name__ == "__main__":
    main()
