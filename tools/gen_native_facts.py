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
    oal <Lua name> <side> <position>...  with `use_experimental_fxv2_oal` in
                                         `fxmanifest.lua`, the native goes through
                                         FiveM's typed Lua bridge (on `client`,
                                         `server` or RedM's `rdr3` client): each
                                         argument is one parameter (a vector is
                                         not spread), and these values it
                                         returns (0 its own result, then each
                                         out pointer) are booleans, not `false`
                                         or an integer
"""

import json
import re
import sys
import urllib.request
from pathlib import Path

BASE = "https://static.cfx.re/natives/"
OUT = Path(__file__).resolve().parent.parent / "crates" / "ide" / "data" / "native_facts.txt"


def load_text(folder, name):
    if folder:
        return (Path(folder) / name).read_text(encoding="utf-8")
    with urllib.request.urlopen(BASE + name) as r:
        return r.read().decode("utf-8")


def load(folder, name):
    return json.loads(load_text(folder, name))


def rdr3_natives(text):
    """The natives of `natives_rdr3.lua`, the codegen definitions FiveM builds
    RedM's from, in the shape of the JSON data (`XPtr` is `X*`)."""
    out = []
    for block in re.split(r'^native "', text, flags=re.M)[1:]:
        args = re.search(r"arguments \{(.*?)^\s*\}", block, re.S | re.M)
        types = re.findall(r'^\s*(\w+) "', args.group(1), re.M) if args else []
        ret = re.search(r'^\s*returns "([^"]*)"', block, re.M)
        out.append({
            "name": block.split('"', 1)[0],
            "params": [{"type": t[:-3] + "*" if t.endswith("Ptr") else t} for t in types],
            "results": ret.group(1) if ret else "void",
            "aliases": re.findall(r'^\s*alias "([^"]*)"', block, re.M),
        })
    return out


def library_return_counts(folder):
    """How many values each function of the RedM library files lists in its
    `---@return` (they come from another source than the codegen data)."""
    counts = {}
    for f in sorted(folder.glob("*.lua")):
        ret = None
        for line in f.read_text(encoding="utf-8").splitlines():
            if line.startswith("---@return"):
                ret = line
            m = re.match(r"function ([\w.]+)\(", line)
            if m:
                counts.setdefault(m.group(1), set()).add(len(ret[len("---@return"):].split(",")) if ret else 0)
                ret = None
    return counts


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


# citizenfx/fivem ext/natives/codegen_out_native_lua.lua: natives the typed
# bridge leaves to the old one.
UNSUPPORTED = {
    "DELETE_ENTITY", "DELETE_OBJECT", "DELETE_PED", "DELETE_VEHICLE", "DELETE_MISSION_TRAIN",
    "SET_ENTITY_AS_NO_LONGER_NEEDED", "SET_OBJECT_AS_NO_LONGER_NEEDED", "SET_PED_AS_NO_LONGER_NEEDED",
    "SET_VEHICLE_AS_NO_LONGER_NEEDED", "SET_MISSION_TRAIN_AS_NO_LONGER_NEEDED", "VAR_STRING",
    "SET_RUNTIME_TEXTURE_ARGB_DATA", "SET_STATE_BAG_VALUE", "PERFORM_HTTP_REQUEST_INTERNAL",
    "TRIGGER_CLIENT_EVENT_INTERNAL", "TRIGGER_EVENT_INTERNAL", "TRIGGER_LATENT_CLIENT_EVENT_INTERNAL",
    "TRIGGER_LATENT_SERVER_EVENT_INTERNAL", "TRIGGER_SERVER_EVENT_INTERNAL", "DRAW_GIZMO",
    "GET_MAPDATA_ENTITY_MATRIX", "GET_PED_NEARBY_PEDS", "GET_PED_NEARBY_VEHICLES", "TRIGGER_SCRIPT_EVENT",
    "_TRIGGER_SCRIPT_EVENT_2", "_GET_ALL_VEHICLES", "GET_PED_DRAWABLE_VARIATION", "GET_PED_PALETTE_VARIATION",
    "GET_PED_TEXTURE_VARIATION", "SET_PED_COMPONENT_VARIATION", "IS_VEHICLE_WINDOW_INTACT",
    "FIX_VEHICLE_WINDOW", "REMOVE_VEHICLE_WINDOW", "ROLL_DOWN_WINDOW", "ROLL_UP_WINDOW",
    "SMASH_VEHICLE_WINDOW", "NETWORK_OVERRIDE_CLOCK_TIME",
}


def native_type(t):
    """codegen_types.lua: the native type of a type of the data (`Ped` is an
    int, `char*` a string)."""
    base = t[:-1] if is_pointer(t) else t
    if base in ("char*", "const char*"):
        return "string"
    if base in ("BOOL", "bool"):
        return "bool"
    if base == "float":
        return "float"
    if base == "Vector3":
        return "vector3"
    if base in ("func", "object"):
        return base
    if base == "Any*":
        return "Any*"
    return "int"


def oal_booleans(n):
    """The return positions the typed bridge gives as booleans, or None when it
    leaves the native to the old bridge (codegen_out_native_lua.lua isSafeNative):
    a name, no unsupported one, only int / float / bool / string arguments,
    out pointers of those or of a vector (not `Any*`, not a native whose only
    pointer is its last argument), a trivial result."""
    if n["name"].startswith("0x") or n["name"] in UNSUPPORTED:
        return None
    params = n.get("params") or []
    pointers = [p for p in params if is_pointer(p["type"])]
    single = len(pointers) == 1 and bool(params) and is_pointer(params[-1]["type"])
    for p in params:
        nt = native_type(p["type"])
        if is_pointer(p["type"]):
            if p["type"] == "Any*" or single or nt not in ("int", "float", "bool", "string", "vector3"):
                return None
        elif nt not in ("int", "float", "bool", "string"):
            return None
    results = n.get("results") or "void"
    rets = []
    if results != "void":
        if results == "Any*" or native_type(results) not in ("int", "float", "bool", "string", "vector3", "object"):
            return None
        rets.append(results)
    rets += [p["type"] for p in pointers]
    return [i for i, t in enumerate(rets) if native_type(t) == "bool"]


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
    renamed, enhanced, server, handle, oal, oal_clash = {}, {}, set(), {}, {}, set()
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
        bools = oal_booleans(n)
        apiset = n.get("apiset") or "client"
        for side in ("client", "server"):
            if apiset not in (side, "shared"):
                continue
            # Two natives of one name on a side: the typed bridge only when
            # both agree (`GetCurrentPedWeapon` is a client BOOL and a server
            # Hash, two sides).
            for name in [new] + [lua_name(a) for a in n.get("aliases") or [] if lua_name(a) not in names]:
                if (name, side) in oal and oal[(name, side)] != bools:
                    oal_clash.add((name, side))
                oal[(name, side)] = None if (name, side) in oal_clash else bools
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
    # RedM's client: its game natives and the CFX natives of RedM or of every
    # game (codegen.lua `matchApiSet`), kept where the library's function of
    # the name lists as many values as the native gives.
    rdr, rdr_clash, mismatched = {}, set(), set()
    cfx_rdr = [n for ns in load(folder, "natives_cfx.json").values() for n in ns.values() if n.get("name") and n.get("game") in (None, "rdr3") and (n.get("apiset") or "client") in ("client", "shared")]
    lib = library_return_counts(OUT.parent.parent / "library" / "fivem" / "natives" / "RDR3")
    for n in rdr3_natives(load_text(folder, "natives_rdr3.lua")) + cfx_rdr:
        bools = oal_booleans(n)
        values = (0 if (n.get("results") or "void") == "void" else 1) + sum(1 for p in n.get("params") or [] if is_pointer(p["type"]))
        for name in {lua_name(n["name"])} | {lua_name(a) for a in n.get("aliases") or []}:
            if name not in lib:
                continue
            if bools is not None and lib[name] != {values}:
                mismatched.add(name)
                continue
            if name in rdr and rdr[name] != bools:
                rdr_clash.add(name)
            rdr[name] = None if name in rdr_clash else bools
    lines += [f"oal {n} {side} {' '.join(map(str, b))}".rstrip() for (n, side), b in sorted(oal.items()) if b is not None]
    lines += [f"oal {n} rdr3 {' '.join(map(str, b))}".rstrip() for n, b in sorted(rdr.items()) if b is not None and n not in mismatched]
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    print(f"{OUT}: {len(renamed)} renamed, {len(enhanced)} enhanced, {len(server)} enhanced-server, {sum(1 for k in handle.values() if any(x != "-" for x in k))} handle, {sum(1 for b in oal.values() if b is not None)} oal ({len(oal_clash)} names two natives of a side disagree on, left out); RedM {sum(1 for n, b in rdr.items() if b is not None and n not in mismatched)} oal ({len(rdr_clash)} disagreeing, {len(mismatched)} whose library function lists other values, left out)")


if __name__ == "__main__":
    main()
