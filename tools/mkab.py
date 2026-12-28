#!/usr/bin/env python3
# The A/B start disk (docs/ARCHITECTURE.md, "A/B start") – the layout the installer writes
# (kernel/install.rs) and what tests/update-test.sh starts QEMU from:
#
#   GPT (tools/mkusb.py's code: protective MBR, both headers and tables with their CRC32)
#   partition 1  "DeSo boot" – type EFI System, 512 MiB from 1 MiB: FAT32 with 4 KiB clusters, its
#                data area on a 4 KiB boundary of the disk (reserved sectors chosen for it), and
#                /EFI/BOOT/BOOTX64.EFI   the selector (build/dssel.efi)
#                /EFI/DESO/A.EFI, B.EFI  the slots (build/deso.efi – DSB with its kernel)
#                /EFI/DESO/A.SIG, B.SIG  their signatures (tools/desopkg.py sign-efi)
#                /EFI/DESO/STATE         8 KiB, two copies (common/bootstate.rs): copy 0 a fresh
#                                        state (generation 1, A active, both good), copy 1 zeros
#   partition 2  "DeSo system" – the rest (at most 64 GiB), an empty DeSoFS (tools/mkdesofs.py)
#
#   python3 tools/mkab.py image FILE --size-mib N --selector dssel.efi --efi deso.efi --sig deso.sig
#   python3 tools/mkab.py state FILE                    the state as UPDATE TEST prints it
#   python3 tools/mkab.py set FILE key=value ...         a new state written as the system would
#                (into the older copy, generation + 1): active=A|B trial=-|A|B started=0|1
#                A=good|bad|writing B=…  (the tests' own starting points)
#   python3 tools/mkab.py damage FILE newest|both|slotA|slotB|byteA|byteB|nosigA|nosigB
#                                                        a copy / both copies / a slot's program header /
#                                                        its last byte damaged / its signature deleted
#   python3 tools/mkab.py restore FILE A|B deso.efi      a damaged slot file written back in place
#   python3 tools/mkab.py places FILE                    the disk sectors of the two copies
#
# The state's format here and in Rust (common/bootstate.rs) must agree byte for byte: the
# kernel reads what this tool writes and the other way round (UPDATE TEST).
import argparse
import hashlib
import os
import struct
import sys
import time
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import mkdesofs  # noqa: E402
import mkusb  # noqa: E402

SECTOR = 512
P1_START = 2048
BOOT_SECTORS = 512 * 2048  # 512 MiB: >= 65 525 clusters of 4 KiB (FAT32's minimum)
P2_START = P1_START + BOOT_SECTORS
SPC = 8  # 4 KiB clusters
CLUSTER = SPC * SECTOR

COPY = 4096
MAGIC = b"DESOSTAT"
SLOTS = {"A": 1, "B": 2, "-": 0}
STATES = {"good": 1, "bad": 2, "writing": 3}


class Fail(Exception):
    pass


# ---------------------------------------------------------------- the state (common/bootstate.rs)

def encode(gen, active, trial, started, sa, sb):
    b = bytearray(COPY)
    b[0:8] = MAGIC
    struct.pack_into("<IIQBBBBB", b, 8, 1, 0, gen, active, trial, started, sa, sb)
    struct.pack_into("<I", b, COPY - 4, zlib.crc32(bytes(b[:COPY - 4])) & 0xFFFFFFFF)
    return bytes(b)


def decode(b):
    if len(b) != COPY or b[:8] != MAGIC:
        return None
    ver, zero, gen, active, trial, started, sa, sb = struct.unpack_from("<IIQBBBBB", b, 8)
    if ver != 1 or zero != 0 or struct.unpack_from("<I", b, COPY - 4)[0] != zlib.crc32(b[:COPY - 4]) & 0xFFFFFFFF:
        return None
    if any(b[29:COPY - 4]) or started > 1:
        return None
    slots = [sa, sb]
    if active not in (1, 2) or trial not in (0, 3 - active) or (trial == 0 and started) \
            or any(s not in (1, 2, 3) for s in slots) or slots[active - 1] != 1 or (trial and slots[trial - 1] != 1):
        return None
    return {"gen": gen, "active": active, "trial": trial, "started": started, "slots": slots}


def current(f):
    a, b = decode(f[:COPY]), decode(f[COPY:])
    if a and b:
        return (1, b) if b["gen"] > a["gen"] else (0, a)
    if a:
        return (0, a)
    if b:
        return (1, b)
    return None


def describe(cur):
    if cur is None:
        return "none"
    k, s = cur
    name = {0: "-", 1: "A", 2: "B"}
    st = {1: "good", 2: "bad", 3: "writing"}
    return "copy %d generation %d active %s trial %s started %d A %s B %s" % (
        k, s["gen"], name[s["active"]], name[s["trial"]], s["started"], st[s["slots"][0]], st[s["slots"][1]])


# ---------------------------------------------------------------- FAT32 with 4 KiB clusters

def short(name):
    base, _, ext = name.partition(".")
    return base.upper().ljust(8).encode() + ext.upper().ljust(3).encode()


def fat32_boot(files, sectors, hidden, now):
    """The FAT32 of "DeSo boot": `files` = {"EFI/BOOT/BOOTX64.EFI": bytes, ...} (8.3 names, two
    levels of directories).  Returns (the bytes from the start of the partition to the end of
    the last used cluster, the data area's first sector on the partition)."""
    nfats = 2
    reserved = 32
    while True:
        fatsz = -(-(sectors - reserved) // ((256 * SPC + nfats) // 2))
        data0 = reserved + nfats * fatsz
        if (hidden + data0) % SPC == 0:
            break
        reserved += 1
    clusters = (sectors - data0) // SPC
    if clusters < 65525 or (clusters + 2) * 4 > fatsz * SECTOR:
        raise Fail("DeSo boot geometry: %d clusters" % clusters)
    # Directories: root -> EFI -> BOOT, DESO.
    dirs = {"": [], "EFI": []}
    for p in files:
        d, _, n = p.rpartition("/")
        dirs.setdefault(d, []).append(n)
        if d.count("/") == 1 and d.split("/")[1] not in dirs["EFI"]:
            dirs["EFI"].append(d.split("/")[1])
    dirs[""].append("EFI")
    order = ["", "EFI"] + sorted(d for d in dirs if d not in ("", "EFI"))
    alloc = {}
    nxt = 2
    for d in order:
        alloc[d] = (nxt, 1)
        nxt += 1
    for p in sorted(files):
        n = max(1, -(-len(files[p]) // CLUSTER))
        alloc[p] = (nxt, n)
        nxt += n
    used = nxt - 2
    if used > clusters:
        raise Fail("the files do not fit into DeSo boot")
    fat = bytearray(nxt * 4)
    struct.pack_into("<II", fat, 0, 0x0FFFFFF8, 0x0FFFFFFF)
    for key, (c0, n) in alloc.items():
        for i in range(n):
            struct.pack_into("<I", fat, (c0 + i) * 4, 0x0FFFFFFF if i == n - 1 else c0 + i + 1)
    data = bytearray(used * CLUSTER)

    def put(c, b):
        data[(c - 2) * CLUSTER:(c - 2) * CLUSTER + len(b)] = b

    for d in order:
        c, _ = alloc[d]
        ents = []
        if d == "":
            ents.append(mkusb.dir_entry(b"DESO BOOT  ", 0x08, 0, 0, now))
        else:
            parent = d.rpartition("/")[0]
            ents.append(mkusb.dir_entry(b".          ", 0x10, c, 0, now))
            ents.append(mkusb.dir_entry(b"..         ", 0x10, 0 if parent == "" else alloc[parent][0], 0, now))
        for n in dirs[d]:
            full = (d + "/" + n) if d else n
            if full in files:
                ents.append(mkusb.dir_entry(short(n), 0x20, alloc[full][0], len(files[full]), now))
            else:
                ents.append(mkusb.dir_entry(short(n), 0x10, alloc[full][0], 0, now))
        put(c, b"".join(ents))
    for p in files:
        put(alloc[p][0], files[p])
    volid = struct.unpack("<I", os.urandom(4))[0]
    bs = bytearray(SECTOR)
    bs[0:3] = b"\xEB\x58\x90"
    bs[3:11] = b"MSWIN4.1"
    struct.pack_into("<HBHBHHBHHHII", bs, 11, SECTOR, SPC, reserved, nfats, 0, 0, 0xF8, 0, 32, 64, hidden, sectors)
    struct.pack_into("<IHHIHH", bs, 36, fatsz, 0, 0, 2, 1, 6)
    struct.pack_into("<BBBI11s8s", bs, 64, 0x80, 0, 0x29, volid, b"DESO BOOT  ", b"FAT32   ")
    bs[510:512] = b"\x55\xaa"
    fsinfo = bytearray(SECTOR)
    struct.pack_into("<I", fsinfo, 0, 0x41615252)
    struct.pack_into("<III", fsinfo, 484, 0x61417272, clusters - used, nxt)
    struct.pack_into("<I", fsinfo, 508, 0xAA550000)
    res = bytearray(reserved * SECTOR)
    res[0:SECTOR] = bs
    res[SECTOR:2 * SECTOR] = fsinfo
    res[6 * SECTOR:7 * SECTOR] = bs
    res[7 * SECTOR:8 * SECTOR] = fsinfo
    fat_area = bytes(fat).ljust(fatsz * SECTOR, b"\0")
    return bytes(res) + fat_area * nfats + bytes(data), data0


class Fat:
    """Reads the FAT32 of partition 1 of an image: where a file's bytes lie."""

    def __init__(self, t, base):
        self.t, self.base = t, base
        bs = t.read(base, SECTOR)
        if bs[510:512] != b"\x55\xaa" or bs[82:90] != b"FAT32   ":
            raise Fail("DeSo boot: no FAT32")
        self.spc, self.res, self.nfats = struct.unpack_from("<BHB", bs, 13)
        self.fatsz, self.root = struct.unpack_from("<I", bs, 36)[0], struct.unpack_from("<I", bs, 44)[0]
        self.fat0 = base + self.res * SECTOR
        self.data0 = self.fat0 + self.nfats * self.fatsz * SECTOR
        self.cl = self.spc * SECTOR

    def chain(self, c):
        out = []
        while 2 <= c < 0x0FFFFFF8:
            out.append(c)
            c = struct.unpack("<I", self.t.read(self.fat0 + c * 4, 4))[0] & 0x0FFFFFFF
        return out

    def entry(self, path):
        cur = self.root
        names = path.split("/")
        for k, n in enumerate(names):
            want = short(n)
            d = b"".join(self.t.read(self.data0 + (x - 2) * self.cl, self.cl) for x in self.chain(cur))
            hit = None
            for i in range(0, len(d), 32):
                e = d[i:i + 32]
                if e[0] == 0:
                    break
                if e[0] != 0xE5 and e[11] != 0x0F and e[:11] == want:
                    hit = e
                    break
            if hit is None:
                raise Fail("DeSo boot: %s not found" % path)
            cur = (struct.unpack_from("<H", hit, 20)[0] << 16) | struct.unpack_from("<H", hit, 26)[0]
        return cur, struct.unpack_from("<I", hit, 28)[0]

    def entry_place(self, path):
        """Byte offset in the image of the file's directory entry."""
        d, _, name = path.rpartition("/")
        for x in self.chain(self.entry(d)[0]):
            o = self.data0 + (x - 2) * self.cl
            b = self.t.read(o, self.cl)
            for i in range(0, len(b), 32):
                if b[i + 11] != 0x0F and b[i:i + 11] == short(name):
                    return o + i
        raise Fail("DeSo boot: %s not found" % path)

    def place(self, path, off):
        """Byte offset in the image of byte `off` of the file."""
        c, size = self.entry(path)
        ch = self.chain(c)
        if off >= size:
            raise Fail("%s: offset beyond the file" % path)
        return self.data0 + (ch[off // self.cl] - 2) * self.cl + off % self.cl

    def read(self, path):
        c, size = self.entry(path)
        return b"".join(self.t.read(self.data0 + (x - 2) * self.cl, self.cl) for x in self.chain(c))[:size]


# ---------------------------------------------------------------- the work

def layout(total):
    last_usable = total - 1 - mkusb.TABLE_SECTORS - 1
    p2_len = min(last_usable - P2_START + 1, mkusb.P2_MAX) // mkusb.ALIGN * mkusb.ALIGN
    if p2_len < mkusb.P2_MIN:
        raise Fail("too small: needs at least %d MiB" % ((P2_START + mkusb.P2_MIN + mkusb.ALIGN) * SECTOR >> 20))
    return (P1_START, P2_START - 1), (P2_START, P2_START + p2_len - 1)


def gpt(total, p1, p2):
    table = mkusb.gpt_entry(mkusb.ESP_TYPE, os.urandom(16), p1[0], p1[1], "DeSo boot")
    table += mkusb.gpt_entry(mkusb.DESO_SYSTEM, os.urandom(16), p2[0], p2[1], "DeSo system")
    # mkusb.gpt() names its partitions itself; the same headers with this table.
    out = mkusb.gpt(total, p1, p2)
    table = table.ljust(mkusb.ENTRIES * mkusb.ENTRY_SIZE, b"\0")
    tcrc = zlib.crc32(table) & 0xFFFFFFFF
    disk_guid = os.urandom(16)
    first_usable = 2 + mkusb.TABLE_SECTORS
    last_usable = total - 1 - mkusb.TABLE_SECTORS - 1
    mbr = out[0][1][:SECTOR]
    return [
        (0, mbr + mkusb.gpt_header(1, total - 1, first_usable, last_usable, disk_guid, 2, tcrc) + table),
        ((total - 1 - mkusb.TABLE_SECTORS) * SECTOR, table + mkusb.gpt_header(total - 1, 1, first_usable, last_usable, disk_guid, total - 1 - mkusb.TABLE_SECTORS, tcrc)),
    ]


def open_img(path):
    t = mkusb.open_image(path, 0, False)
    parts = mkusb.read_gpt(t.read, t.size // SECTOR)
    if len(parts) != 2 or parts[0][0] != mkusb.ESP_TYPE:
        raise Fail("%s: not an A/B disk" % path)
    return t, Fat(t, parts[0][1] * SECTOR)


def cmd_image(a):
    sel = open(a.selector, "rb").read()
    efi = open(a.efi, "rb").read()
    sig = open(a.sig, "rb").read()
    if not sel.startswith(b"MZ") or not efi.startswith(b"MZ"):
        raise Fail("the selector and the slot must be EFI programs")
    t = mkusb.open_image(a.image, a.size_mib, True)
    total = t.size // SECTOR
    p1, p2 = layout(total)
    now = int(time.time())
    state = encode(1, 1, 0, 0, 1, 1) + bytes(COPY)
    files = {"EFI/BOOT/BOOTX64.EFI": sel, "EFI/DESO/A.EFI": efi, "EFI/DESO/B.EFI": efi,
             "EFI/DESO/A.SIG": sig, "EFI/DESO/B.SIG": sig, "EFI/DESO/STATE": state}
    fs, _ = fat32_boot(files, p1[1] - p1[0] + 1, p1[0], now)
    t.write(0, bytes(P1_START * SECTOR))
    t.write(p1[0] * SECTOR, fs)
    blocks = (p2[1] - p2[0] + 1) * SECTOR // mkdesofs.BLOCK
    mkdesofs.format_fd(t.fd, p2[0] * SECTOR, blocks, os.urandom(16), now, "DESO")
    for off, data in gpt(total, p1, p2):
        t.write(off, data)
    t.flush()
    # Read back: the files and where the two copies lie.
    t2, fat = open_img(a.image)
    for p, b in files.items():
        if fat.read(p) != b:
            raise Fail("%s read back differs" % p)
    places = [fat.place("EFI/DESO/STATE", k * COPY) for k in (0, 1)]
    if any(p % 4096 for p in places) or places[0] // CLUSTER == places[1] // CLUSTER:
        raise Fail("STATE not aligned: %s" % places)
    print("mkab: %s: DeSo boot %d MiB (selector, A, B, STATE at sectors %d and %d), DeSo system %d MiB (DeSoFS %d blocks)"
          % (a.image, BOOT_SECTORS * SECTOR >> 20, places[0] // SECTOR, places[1] // SECTOR, (p2[1] - p2[0] + 1) * SECTOR >> 20, blocks))


def state_file(t, fat):
    return b"".join(t.read(fat.place("EFI/DESO/STATE", k * COPY), COPY) for k in (0, 1))


def cmd_state(a):
    t, fat = open_img(a.image)
    print(describe(current(state_file(t, fat))))


def cmd_set(a):
    t, fat = open_img(a.image)
    cur = current(state_file(t, fat))
    if cur is None:
        k, s = 1, {"gen": 0, "active": 1, "trial": 0, "started": 0, "slots": [1, 1]}
    else:
        k, s = cur
    for kv in a.values:
        key, _, v = kv.partition("=")
        if key == "active":
            s["active"] = SLOTS[v]
        elif key == "trial":
            s["trial"] = SLOTS[v]
        elif key == "started":
            s["started"] = int(v)
        elif key in ("A", "B"):
            s["slots"][SLOTS[key] - 1] = STATES[v]
        else:
            raise Fail("unknown key %r" % key)
    s["gen"] += 1
    b = encode(s["gen"], s["active"], s["trial"], s["started"], s["slots"][0], s["slots"][1])
    if decode(b) is None:
        raise Fail("that state is not valid (the rules of common/bootstate.rs)")
    t.write(fat.place("EFI/DESO/STATE", (1 - k) * COPY), b)
    t.flush()
    print(describe(current(state_file(t, fat))))


def cmd_damage(a):
    t, fat = open_img(a.image)
    cur = current(state_file(t, fat))
    junk = b"\xA5" * 64
    if a.what == "newest":
        if cur is None:
            raise Fail("no valid copy")
        t.write(fat.place("EFI/DESO/STATE", cur[0] * COPY) + 100, junk)
    elif a.what == "both":
        for k in (0, 1):
            t.write(fat.place("EFI/DESO/STATE", k * COPY) + 100, junk)
    elif a.what in ("slotA", "slotB"):
        # The PE header: the firmware refuses to load it.
        t.write(fat.place("EFI/DESO/%s.EFI" % a.what[-1], 0), b"\0" * 512)
    elif a.what in ("byteA", "byteB"):
        # One bit of the file's last byte: still a program the firmware loads, no longer the
        # signed one.
        path = "EFI/DESO/%s.EFI" % a.what[-1]
        o = fat.place(path, fat.entry(path)[1] - 1)
        t.write(o, bytes([t.read(o, 1)[0] ^ 1]))
    elif a.what in ("nosigA", "nosigB"):
        # The signature file deleted (its directory entry; the cluster stays allocated).
        t.write(fat.entry_place("EFI/DESO/%s.SIG" % a.what[-1]), b"\xE5")
    else:
        raise Fail("damage: newest, both, slotA, slotB, byteA, byteB, nosigA or nosigB")
    t.flush()
    print("mkab: %s damaged; state now: %s" % (a.what, describe(current(state_file(t, fat)))))


def cmd_restore(a):
    t, fat = open_img(a.image)
    efi = open(a.efi, "rb").read()
    path = "EFI/DESO/%s.EFI" % a.slot
    c, size = fat.entry(path)
    if size != len(efi):
        raise Fail("%s holds %d bytes, the file %d" % (path, size, len(efi)))
    for i, x in enumerate(fat.chain(c)):
        t.write(fat.data0 + (x - 2) * fat.cl, efi[i * fat.cl:(i + 1) * fat.cl])
    t.flush()
    if fat.read(path) != efi:
        raise Fail("%s read back differs" % path)
    print("mkab: slot %s written back" % a.slot)


def cmd_places(a):
    t, fat = open_img(a.image)
    print(" ".join(str(fat.place("EFI/DESO/STATE", k * COPY) // SECTOR) for k in (0, 1)))


def cmd_sum(a):
    """One SHA-256 over everything DeSo OS could write: every file of the A/B start, the partition
    table and the whole "DeSo system" partition.  Then the names in the root of DeSo boot – the
    firmware itself may keep its settings there (OVMF without a variable store: "NvVars")."""
    t, fat = open_img(a.image)
    h = hashlib.sha256()
    for p in ("EFI/BOOT/BOOTX64.EFI", "EFI/DESO/A.EFI", "EFI/DESO/B.EFI", "EFI/DESO/A.SIG", "EFI/DESO/B.SIG", "EFI/DESO/STATE"):
        b = fat.read(p)
        h.update(b"%s %d\n" % (p.encode(), len(b)) + b)
    h.update(t.read(0, P1_START * SECTOR))
    first, last = mkusb.read_gpt(t.read, t.size // SECTOR)[1][1:3]
    o, end = first * SECTOR, (last + 1) * SECTOR
    while o < end:
        n = min(8 << 20, end - o)
        h.update(t.read(o, n))
        o += n
    root = b"".join(t.read(fat.data0 + (x - 2) * fat.cl, fat.cl) for x in fat.chain(fat.root))
    names = []
    for i in range(0, len(root), 32):
        e = root[i:i + 32]
        if e[0] == 0:
            break
        if e[0] != 0xE5 and e[11] != 0x0F and not e[11] & 0x08:
            names.append(e[:11].decode("ascii", "replace").rstrip())
    print("%s root: %s" % (h.hexdigest(), ", ".join(names)))


def main():
    ap = argparse.ArgumentParser(description="The A/B start disk: DeSo boot + DeSo system.")
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("image")
    p.add_argument("image")
    p.add_argument("--size-mib", type=int, required=True)
    p.add_argument("--selector", required=True)
    p.add_argument("--efi", required=True)
    p.add_argument("--sig", required=True)
    p = sub.add_parser("state")
    p.add_argument("image")
    p = sub.add_parser("set")
    p.add_argument("image")
    p.add_argument("values", nargs="+")
    p = sub.add_parser("damage")
    p.add_argument("image")
    p.add_argument("what")
    p = sub.add_parser("restore")
    p.add_argument("image")
    p.add_argument("slot", choices=["A", "B"])
    p.add_argument("efi")
    p = sub.add_parser("places")
    p.add_argument("image")
    p = sub.add_parser("sum")
    p.add_argument("image")
    a = ap.parse_args()
    try:
        {"image": cmd_image, "state": cmd_state, "set": cmd_set, "damage": cmd_damage, "restore": cmd_restore, "places": cmd_places, "sum": cmd_sum}[a.cmd](a)
    except (Fail, mkusb.Fail) as e:
        sys.exit("mkab: %s" % e)


if __name__ == "__main__":
    main()
