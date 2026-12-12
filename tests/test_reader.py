import pytest

from sideload_signer.ipa.model import BundleKind
from sideload_signer.ipa.reader import IpaError, extract_ipa, inspect_app

from builders import info_plist, ipa, macho, sample_app_files


def unpack(tmp_path, files):
    src = tmp_path / "in.ipa"
    src.write_bytes(ipa(files))
    root = tmp_path / "root"
    root.mkdir()
    extract_ipa(src, root)
    return root


def test_inspects_app_and_extensions(tmp_path):
    root = unpack(tmp_path, sample_app_files(groups_app=["group.com.example.demo"]))
    app = inspect_app(root)
    assert app.bundle_id == "com.example.demo"
    assert app.version == "1.2.3" and app.build == "45" and app.minimum_os == "15.0"
    assert [b.relpath for b in app.bundles] == ["", "PlugIns/Share.appex"]
    ext = app.nested[0]
    assert ext.kind is BundleKind.EXTENSION
    assert ext.extension_point == "com.apple.share-services"
    assert ext.app_groups == ["group.com.example.demo"]


def test_classifies_watch_apps_and_app_clips(tmp_path):
    files = sample_app_files(ext_ids=())
    files["Payload/Demo.app/Watch/W.app/Info.plist"] = info_plist("com.example.demo.watch", "W")
    files["Payload/Demo.app/Watch/W.app/W"] = macho({})
    files["Payload/Demo.app/AppClips/C.app/Info.plist"] = info_plist("com.example.demo.clip", "C")
    files["Payload/Demo.app/AppClips/C.app/C"] = macho({})
    kinds = {b.relpath: b.kind for b in inspect_app(unpack(tmp_path, files)).nested}
    assert kinds == {"AppClips/C.app": BundleKind.APP_CLIP, "Watch/W.app": BundleKind.WATCH_APP}


def test_ignores_helper_apps_inside_frameworks(tmp_path):
    files = sample_app_files(ext_ids=())
    files["Payload/Demo.app/Frameworks/X.framework/Helper.app/Info.plist"] = info_plist("x.helper", "H")
    assert inspect_app(unpack(tmp_path, files)).nested == []


def test_records_broken_extension_instead_of_failing(tmp_path):
    files = sample_app_files()
    del files["Payload/Demo.app/PlugIns/Share.appex/Share"]
    app = inspect_app(unpack(tmp_path, files))
    assert "executable missing" in app.nested[0].problems


def test_detects_app_group_redirect_tweak(tmp_path):
    files = sample_app_files(ext_ids=())
    files["Payload/Demo.app/Demo"] = macho({}, dylibs=("@rpath/zxPluginsInject.dylib",))
    app = inspect_app(unpack(tmp_path, files))
    assert app.redirects_app_groups
    assert app.injected_dylibs == ["@rpath/zxPluginsInject.dylib"]


def test_accepts_app_without_payload_folder(tmp_path):
    files = {k.removeprefix("Payload/"): v for k, v in sample_app_files(ext_ids=()).items()}
    app = inspect_app(unpack(tmp_path, files))
    assert app.app_path.parent.name == "Payload"


def test_skips_macosx_junk_and_path_traversal(tmp_path):
    files = sample_app_files(ext_ids=())
    files["__MACOSX/Payload/._Demo.app"] = b"junk"
    files["../evil.txt"] = b"nope"
    root = unpack(tmp_path, files)
    assert not (root / "__MACOSX").exists()
    assert not (tmp_path / "evil.txt").exists()


def test_rejects_non_zip(tmp_path):
    bad = tmp_path / "x.ipa"
    bad.write_bytes(b"not a zip")
    with pytest.raises(IpaError):
        extract_ipa(bad, tmp_path)


def test_rejects_ipa_without_app(tmp_path):
    root = unpack(tmp_path, {"Payload/readme.txt": b"hi"})
    with pytest.raises(IpaError):
        inspect_app(root)


def test_decodes_utf8_names_without_flag(tmp_path):
    """Some tools store UTF-8 names without setting the UTF-8 flag (bit 11)."""
    placeholder, real = b"GrXXXXe.txt", "Grüße.txt".encode()
    assert len(placeholder) == len(real)
    files = sample_app_files(ext_ids=())
    files["Payload/Demo.app/de.lproj/" + placeholder.decode()] = b"x"
    src = tmp_path / "in.ipa"
    src.write_bytes(ipa(files).replace(placeholder, real))
    root = tmp_path / "root"
    root.mkdir()
    extract_ipa(src, root)
    assert (root / "Payload/Demo.app/de.lproj/Grüße.txt").exists()


def test_review_matches_full_inspection_without_unpacking_resources(tmp_path):
    files = sample_app_files()
    files["Payload/Demo.app/Assets.car"] = b"large resource"
    files["Payload/Demo.app/Watch/W.app/Info.plist"] = info_plist("com.example.demo.watch", "W")
    files["Payload/Demo.app/Watch/W.app/W"] = macho({})
    files["Payload/Demo.app/PlugIns/Broken.appex/file"] = b"no plist"
    files["Payload/Demo.app/Frameworks/X.framework/Helper.app/Info.plist"] = info_plist("x.helper", "H")
    full = unpack(tmp_path, dict(reversed(files.items())))
    review = tmp_path / "review"
    review.mkdir()
    extract_ipa(tmp_path / "in.ipa", review, review_only=True)
    assert inspect_app(review).to_dict() == inspect_app(full).to_dict()
    assert not (review / "Payload/Demo.app/Assets.car").exists()
    assert (full / "Payload/Demo.app/Assets.car").is_file()
