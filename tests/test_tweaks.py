import io
import tarfile

from sideload_signer.ipa.macho import inspect_macho
from sideload_signer.signing.tweaks import SUBSTRATE_RPATH, extract_deb, prepare_tweaks, rewrite_load_paths

from builders import macho

SUBSTRATE = "/Library/Frameworks/CydiaSubstrate.framework/CydiaSubstrate"


def make_deb(files: dict[str, bytes]) -> bytes:
    tar_buf = io.BytesIO()
    with tarfile.open(fileobj=tar_buf, mode="w:gz") as tar:
        for name, data in files.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    members = [("debian-binary", b"2.0\n"), ("control.tar.gz", b""), ("data.tar.gz", tar_buf.getvalue())]
    out = b"!<arch>\n"
    for name, data in members:
        header = f"{name + '/':<16}{0:<12}{0:<6}{0:<6}{100644:<8}{len(data):<10}`\n".encode()
        out += header + data + (b"\n" if len(data) % 2 else b"")
    return out


def test_rewrite_load_paths_in_place():
    data = macho({}, dylibs=(SUBSTRATE, "/usr/lib/libz.dylib"))
    new, changed = rewrite_load_paths(data, {SUBSTRATE: SUBSTRATE_RPATH})
    assert changed == [SUBSTRATE]
    assert inspect_macho(new).dylibs == [SUBSTRATE_RPATH, "/usr/lib/libz.dylib"]
    assert len(new) == len(data)


def test_rewrite_skips_paths_that_do_not_fit():
    data = macho({}, dylibs=("/a.dylib",))
    new, changed = rewrite_load_paths(data, {"/a.dylib": "/a/very/long/path/that/does/not/fit.dylib"})
    assert changed == [] and new == data


def test_deb_tweak_is_unpacked_and_substrate_rewritten(tmp_path):
    deb = tmp_path / "tweak.deb"
    deb.write_bytes(
        make_deb(
            {
                "./Library/MobileSubstrate/DynamicLibraries/Tweak.dylib": macho({}, dylibs=(SUBSTRATE,)),
                "./Library/MobileSubstrate/DynamicLibraries/Tweak.plist": b"{}",
                "./Library/Application Support/Tweak.bundle/res.txt": b"x",
            }
        )
    )
    assert (extract_deb(deb, tmp_path / "x") / "Library/MobileSubstrate/DynamicLibraries/Tweak.dylib").is_file()

    app = tmp_path / "Demo.app"
    (app / "Frameworks/CydiaSubstrate.framework").mkdir(parents=True)
    result = prepare_tweaks([deb], app, tmp_path / "scratch")
    assert [d.name for d in result.dylibs] == ["Tweak.dylib"]
    assert inspect_macho(result.dylibs[0].read_bytes()).dylibs == [SUBSTRATE_RPATH]
    assert "Tweak.bundle" in result.copied
    assert result.warnings == []


def test_warns_when_substrate_is_missing(tmp_path):
    dylib = tmp_path / "T.dylib"
    dylib.write_bytes(macho({}, dylibs=(SUBSTRATE,)))
    app = tmp_path / "Demo.app"
    app.mkdir()
    result = prepare_tweaks([dylib], app, tmp_path / "scratch")
    assert result.warnings and "Cydia Substrate" in result.warnings[0]
