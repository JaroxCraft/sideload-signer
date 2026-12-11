"""Reading IPAs, Mach-O code signatures and provisioning profiles."""
from __future__ import annotations

import plistlib
import re
import struct
import subprocess
import zipfile
from dataclasses import dataclass, field

BUNDLE_RE = r"((?:PlugIns|Extensions)/[^/]+\.appex/)"


@dataclass
class Bundle:
    path: str                 # zip path of the bundle folder, ending with "/"
    bundle_id: str            # CFBundleIdentifier from Info.plist (kept unchanged when signing)
    executable: str
    is_main: bool
    entitlements: dict = field(default_factory=dict)   # entitlements of the input signature

    @property
    def relpath(self) -> str:
        return self.path.split(".app/", 1)[1] if not self.is_main else ""


@dataclass
class IpaInfo:
    name: str
    version: str
    build: str
    main: Bundle
    extensions: list[Bundle]

    @property
    def bundles(self) -> list[Bundle]:
        return [self.main, *self.extensions]


def code_signature_entitlements(data: bytes) -> list[dict]:
    """Entitlements from the LC_CODE_SIGNATURE blob of every Mach-O slice.

    Searching the binary for <plist> is wrong: many apps embed their original
    entitlements as plain data, which looks like a stale signature."""
    found: list[dict] = []

    def macho(off: int) -> None:
        if struct.unpack_from("<I", data, off)[0] != 0xFEEDFACF:
            return
        ncmds = struct.unpack_from("<I", data, off + 16)[0]
        p = off + 32
        for _ in range(ncmds):
            cmd, size = struct.unpack_from("<II", data, p)
            if cmd == 0x1D:  # LC_CODE_SIGNATURE
                sb = off + struct.unpack_from("<I", data, p + 8)[0]
                if struct.unpack_from(">I", data, sb)[0] != 0xFADE0CC0:
                    break
                count = struct.unpack_from(">I", data, sb + 8)[0]
                for i in range(count):
                    slot, boff = struct.unpack_from(">II", data, sb + 12 + i * 8)
                    if slot == 5:  # XML entitlements
                        blen = struct.unpack_from(">I", data, sb + boff + 4)[0]
                        try:
                            found.append(plistlib.loads(data[sb + boff + 8:sb + boff + blen]))
                        except Exception:
                            pass
            p += size

    if len(data) < 8:
        return found
    magic = struct.unpack_from(">I", data, 0)[0]
    if magic in (0xCAFEBABE, 0xCAFEBABF):
        for i in range(struct.unpack_from(">I", data, 4)[0]):
            off = (struct.unpack_from(">IIIII", data, 8 + i * 20)[2] if magic == 0xCAFEBABE
                   else struct.unpack_from(">IIQQII", data, 8 + i * 32)[2])
            macho(off)
    else:
        macho(0)
    return found


def read_ipa(path: str) -> IpaInfo:
    with zipfile.ZipFile(path) as z:
        names = z.namelist()
        plists = [n for n in names if re.fullmatch(r"Payload/[^/]+\.app/Info\.plist", n)]
        if len(plists) != 1:
            raise ValueError("Keine gültige IPA: Payload/<App>.app/Info.plist fehlt.")
        app = plists[0].rsplit("/", 1)[0] + "/"
        ext_paths = sorted({app + m.group(1) for n in names
                            for m in [re.match(re.escape(app) + BUNDLE_RE, n)] if m})
        info = plistlib.loads(z.read(app + "Info.plist"))

        def bundle(p: str, is_main: bool) -> Bundle:
            pl = plistlib.loads(z.read(p + "Info.plist"))
            exe = pl["CFBundleExecutable"]
            try:
                ents = code_signature_entitlements(z.read(p + exe))
            except KeyError:
                ents = []
            return Bundle(p, pl["CFBundleIdentifier"], exe, is_main, ents[0] if ents else {})

        return IpaInfo(
            name=info.get("CFBundleDisplayName") or info.get("CFBundleName") or info["CFBundleIdentifier"],
            version=str(info.get("CFBundleShortVersionString", "")),
            build=str(info.get("CFBundleVersion", "")),
            main=bundle(app, True),
            extensions=[bundle(p, False) for p in ext_paths],
        )


def profile_plist(der: bytes) -> dict:
    out = subprocess.run(["openssl", "smime", "-inform", "der", "-verify", "-noverify"],
                         input=der, capture_output=True, check=False).stdout
    if not out:
        raise ValueError("Profil konnte nicht gelesen werden")
    return plistlib.loads(out)


def verify_signed(path: str) -> tuple[bool, list[str]]:
    """Every bundle must embed a profile whose application-identifier equals the one in its
    code signature and maps back to its Info.plist bundle ID (team segments removed).
    All bundles must share the same first app group (zxPluginsInject redirects into it)."""
    lines: list[str] = []
    ok = True
    info = read_ipa(path)
    app_first = None
    with zipfile.ZipFile(path) as z:
        for b in info.bundles:
            slices = code_signature_entitlements(z.read(b.path + b.executable))
            aids = {e.get("application-identifier", "") for e in slices}
            aid = aids.pop() if len(aids) == 1 else ""
            try:
                prof = profile_plist(z.read(b.path + "embedded.mobileprovision"))
                paid = prof["Entitlements"]["application-identifier"]
            except KeyError:
                paid = "kein Profil"
            team, _, rest = aid.partition(".")
            good = bool(aid) and aid == paid and rest.replace("." + team, "") == b.bundle_id
            note = ""
            groups = slices[0].get("com.apple.security.application-groups") if slices else None
            if groups:
                if b.is_main:
                    app_first = groups[0]
                elif app_first and groups[0] != app_first:
                    good = False
                    note = f" – andere erste App-Gruppe ({groups[0]})"
            if b.is_main and slices:
                note += f" – Push: {slices[0].get('aps-environment', 'aus')}"
            ok &= good
            lines.append(("OK " if good else "FEHLER ") + f"{b.bundle_id} → {aid or '?'}"
                         + ("" if aid == paid else f" (Profil: {paid})") + note)
    return ok, lines
