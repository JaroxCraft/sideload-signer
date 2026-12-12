"""Builders for synthetic test data: tiny Mach-O files, profiles and IPAs.

Nothing here is a real iOS binary; the files only contain the structures the code reads
(load commands, the code signature super blob, the entitlements blob).
"""

from __future__ import annotations

import io
import plistlib
import struct
import zipfile
from datetime import UTC, datetime, timedelta

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.serialization import pkcs12

MH_MAGIC_64 = 0xFEEDFACF


def macho(entitlements: dict | None = None, dylibs: tuple[str, ...] = (), encrypted: bool = False) -> bytes:
    """A minimal 64-bit Mach-O with optional dylib loads, encryption info and code signature."""
    commands: list[bytes] = []
    for name in dylibs:
        raw = name.encode() + b"\0"
        size = (24 + len(raw) + 7) // 8 * 8
        cmd = struct.pack("<IIIIII", 0x0C, size, 24, 0, 0, 0) + raw
        commands.append(cmd.ljust(size, b"\0"))
    if encrypted is not None:
        commands.append(struct.pack("<IIIIII", 0x2C, 24, 0, 0, 1 if encrypted else 0, 0))
    signature = b""
    if entitlements is not None:
        ents = plistlib.dumps(entitlements)
        blob = struct.pack(">II", 0xFADE7171, 8 + len(ents)) + ents
        signature = struct.pack(">III", 0xFADE0CC0, 12 + 8 + len(blob), 1) + struct.pack(">II", 5, 20) + blob
    header_size = 32
    cs_cmd_size = 16 if signature else 0
    sizeofcmds = sum(len(c) for c in commands) + cs_cmd_size
    ncmds = len(commands) + (1 if signature else 0)
    body_offset = header_size + sizeofcmds
    if signature:
        commands.append(struct.pack("<IIII", 0x1D, 16, body_offset, len(signature)))
    header = struct.pack("<IiiIIIII", MH_MAGIC_64, 0x0100000C, 0, 2, ncmds, sizeofcmds, 0, 0)
    return header + b"".join(commands) + signature


def profile(app_id: str, groups: list[str] | None = None, aps: str | None = None, name: str = "Test") -> bytes:
    ents: dict = {"application-identifier": app_id}
    if groups is not None:
        ents["com.apple.security.application-groups"] = groups
    if aps:
        ents["aps-environment"] = aps
    plist = plistlib.dumps(
        {
            "Name": name,
            "UUID": "00000000-0000-0000-0000-000000000000",
            "TeamIdentifier": ["TEAMID1234"],
            "ExpirationDate": datetime(2030, 1, 1) + timedelta(0),
            "ProvisionedDevices": ["device"],
            "Entitlements": ents,
        }
    )
    # Pretend CMS wrapper: some DER-ish bytes around the plist, like a real profile.
    return b"\x30\x82\x10\x00\x06\x09" + plist + b"\xa0\x82\x05\x00"


def info_plist(bundle_id: str, executable: str, **extra) -> bytes:
    return plistlib.dumps(
        {
            "CFBundleIdentifier": bundle_id,
            "CFBundleExecutable": executable,
            "CFBundleShortVersionString": "1.2.3",
            "CFBundleVersion": "45",
            **extra,
        }
    )


def ipa(files: dict[str, bytes]) -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        for name, data in files.items():
            z.writestr(name, data)
    return buf.getvalue()


def sample_app_files(
    app: str = "Payload/Demo.app/",
    groups_app: list[str] | None = None,
    ext_ids: tuple[str, ...] = ("com.example.demo.share",),
    signed: bool = False,
    team: str = "TEAMID1234",
) -> dict[str, bytes]:
    """An app ``com.example.demo`` with one or more extensions under PlugIns/."""

    def ents(bundle_id: str, groups: list[str] | None) -> dict:
        data: dict = {"application-identifier": f"{team}.{bundle_id}"}
        if groups is not None:
            data["com.apple.security.application-groups"] = groups
        return data

    main_id = "com.example.demo"
    files = {
        app + "Info.plist": info_plist(main_id, "Demo", CFBundleDisplayName="Demo", MinimumOSVersion="15.0"),
        app + "Demo": macho(ents(main_id, groups_app)),
    }
    for ext_id in ext_ids:
        name = ext_id.rsplit(".", 1)[-1].capitalize()
        root = f"{app}PlugIns/{name}.appex/"
        files[root + "Info.plist"] = info_plist(
            ext_id, name, NSExtension={"NSExtensionPointIdentifier": "com.apple.share-services"}
        )
        files[root + name] = macho(ents(ext_id, groups_app))
    return files


def credentials(team="TEAM"):
    key = ec.generate_private_key(ec.SECP256R1())
    name = x509.Name([x509.NameAttribute(x509.NameOID.ORGANIZATIONAL_UNIT_NAME, team)])
    now = datetime.now(UTC)
    cert = (
        x509.CertificateBuilder()
        .subject_name(name)
        .issuer_name(name)
        .public_key(key.public_key())
        .serial_number(1)
        .not_valid_before(now)
        .not_valid_after(now + timedelta(days=90))
        .sign(key, hashes.SHA256())
    )
    return {
        "CERT_P12": (
            "cert.p12",
            pkcs12.serialize_key_and_certificates(
                b"test", key, cert, None, serialization.BestAvailableEncryption(b"export secret")
            ),
        ),
        "ASC_KEY_FILE": (
            "key.p8",
            key.private_bytes(
                serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()
            ),
        ),
    }
