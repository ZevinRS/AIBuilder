"""Works out which release added each block and entity, by reading only the needed parts of Mojang's
game downloads. Run after a new Minecraft release: python tools/versions.py"""
import concurrent.futures, io, json, os, re, sys, urllib.request, zipfile

MANIFEST = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json"
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "crates", "core", "data", "versions.json")
# Same block, new name.
RENAMED = {"oak_sign": "sign", "oak_wall_sign": "wall_sign", "dirt_path": "grass_path", "short_grass": "grass", "iron_chain": "chain"}


def get(url, span=None):
    r = urllib.request.Request(url, headers={"Range": f"bytes={span[0]}-{span[1]}"} if span else {})
    for attempt in range(3):
        try:
            with urllib.request.urlopen(r, timeout=30) as f:
                assert span is None or f.status == 206, "server ignored the range"
                return f.read()
        except OSError:
            if attempt == 2:
                raise


class Remote(io.IOBase):
    """A seekable file over HTTP that keeps the end of the file, where a zip lists its contents."""

    def __init__(self, url, size):
        self.url, self.size, self.pos = url, size, 0
        self.start = max(0, size - 3_000_000)
        self.tail = get(url, (self.start, size - 1))

    def seekable(self): return True
    def readable(self): return True
    def tell(self): return self.pos

    def seek(self, n, whence=0):
        self.pos = n + (0, self.pos, self.size)[whence]
        return self.pos

    def read(self, n=-1):
        a = self.pos
        b = self.size if n < 0 else min(self.size, a + n)
        self.pos = b
        if a >= b:
            return b""
        return self.tail[a - self.start:b - self.start] if a >= self.start else get(self.url, (a, b - 1))


def read(v):
    client = json.loads(get(v["url"]))["downloads"]["client"]
    z = zipfile.ZipFile(Remote(client["url"], client["size"]))
    names = z.namelist()
    blocks = {m[1] for n in names if (m := re.fullmatch(r"assets/minecraft/blockstates/(\w+)\.json", n))}
    lang = next(n for n in names if re.fullmatch(r"assets/minecraft/lang/en_us\.(json|lang)", n))
    entities = {m[1] for k in json.loads(z.read(lang)) if (m := re.fullmatch(r"entity\.minecraft\.(\w+)", k))}
    data = 0
    if "version.json" in names:
        w = json.loads(z.read("version.json"))["world_version"]
        data = w if isinstance(w, int) else w["world_version"]
    return v["id"], blocks, entities, data


def main():
    releases = [v for v in json.loads(get(MANIFEST))["versions"] if v["type"] == "release"][::-1]
    releases = releases[next(i for i, v in enumerate(releases) if v["id"] == "1.13"):]
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        found = list(pool.map(read, releases))
    # These came before the game listed its own number.
    early = {"1.13": 1519, "1.13.1": 1628, "1.13.2": 1631}
    out = {"versions": [[id, data or early.get(id, 0)] for id, _, _, data in found], "renamed": {}, "blocks": {}, "entities": {}}
    for i, (id, blocks, entities, _) in enumerate(found):
        for new, old in RENAMED.items():
            if new in blocks and old in out["blocks"] and new not in out["renamed"]:
                out["renamed"][new] = [old, id]
                out["blocks"][new] = out["blocks"].pop(old)
        for kind, names in (("blocks", blocks), ("entities", entities)):
            for n in sorted(names):
                # Listing only what is newer than 1.13 keeps this short.
                out[kind].setdefault(n, id)
    last = found[-1]
    gone = sorted(set(out["blocks"]) - last[1])
    print("no longer in the game:", gone)
    for n in gone:
        del out["blocks"][n]
    for kind in ("blocks", "entities"):
        out[kind] = {n: v for n, v in sorted(out[kind].items()) if v != "1.13"}
    missing = [id for id, d in out["versions"] if not d]
    assert not missing, f"no data version for {missing}"
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        json.dump(out, f, indent=0, separators=(",", ":"))
        f.write("\n")
    print(len(found), "releases,", len(out["blocks"]), "blocks and", len(out["entities"]), "entities newer than 1.13; renamed:", out["renamed"])


main()
