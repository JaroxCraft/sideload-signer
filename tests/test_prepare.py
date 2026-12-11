import plistlib

import pytest

from sideload_signer.ipa.reader import extract_ipa, inspect_app
from sideload_signer.signing.options import OptionsError, SigningOptions
from sideload_signer.signing.prepare import prepare

from builders import info_plist, ipa, macho, sample_app_files


def unpacked(tmp_path, files):
    src = tmp_path / "in.ipa"
    src.write_bytes(ipa(files))
    root = tmp_path / "root"
    root.mkdir()
    extract_ipa(src, root)
    return inspect_app(root)


def plist(app, relpath=""):
    return plistlib.loads((app.app_path / relpath / "Info.plist").read_bytes())


def test_defaults_change_nothing_but_drop_watch_apps(tmp_path):
    files = sample_app_files()
    files["Payload/Demo.app/Watch/W.app/Info.plist"] = info_plist("com.example.demo.watch", "W")
    files["Payload/Demo.app/Watch/W.app/W"] = macho({})
    files["Payload/Demo.app/SC_Info/Demo.sinf"] = b"fairplay"
    app = unpacked(tmp_path, files)
    report = prepare(app, SigningOptions())
    assert report.removed == ["Watch/W.app"]
    assert [b.relpath for b in app.bundles] == ["", "PlugIns/Share.appex"]
    assert plist(app)["CFBundleIdentifier"] == "com.example.demo"
    assert not (app.app_path / "SC_Info").exists()


def test_rename_bundle_id_renames_extensions(tmp_path):
    app = unpacked(tmp_path, sample_app_files())
    report = prepare(app, SigningOptions(bundle_id="dev.me.demo"))
    assert plist(app)["CFBundleIdentifier"] == "dev.me.demo"
    assert plist(app, "PlugIns/Share.appex")["CFBundleIdentifier"] == "dev.me.demo.share"
    assert report.warnings  # push warning


def test_fixes_extension_ids_without_app_prefix(tmp_path):
    app = unpacked(tmp_path, sample_app_files(ext_ids=("org.other.share",)))
    prepare(app, SigningOptions())
    assert plist(app, "PlugIns/Share.appex")["CFBundleIdentifier"] == "com.example.demo.share"


def test_removes_selected_and_broken_extensions(tmp_path):
    files = sample_app_files(ext_ids=("com.example.demo.share", "com.example.demo.widget"))
    del files["Payload/Demo.app/PlugIns/Widget.appex/Widget"]
    app = unpacked(tmp_path, files)
    report = prepare(app, SigningOptions(remove_extensions=["PlugIns/Share.appex"]))
    assert sorted(report.removed) == ["PlugIns/Share.appex", "PlugIns/Widget.appex"]
    assert app.nested == []
    assert any("broken" in w for w in report.warnings)


def test_display_name_version_and_flags(tmp_path):
    files = sample_app_files(ext_ids=())
    files["Payload/Demo.app/en.lproj/InfoPlist.strings"] = b'"CFBundleDisplayName" = "Old";\n"Other" = "x";\n'
    app = unpacked(tmp_path, files)
    prepare(
        app,
        SigningOptions(
            display_name='My "App"',
            version="9.9",
            minimum_os="16.0",
            enable_file_sharing=True,
            remove_device_restrictions=True,
        ),
    )
    info = plist(app)
    assert info["CFBundleDisplayName"] == 'My "App"'
    assert info["CFBundleShortVersionString"] == "9.9"
    assert info["MinimumOSVersion"] == "16.0"
    assert info["UIFileSharingEnabled"] is True
    strings = (app.app_path / "en.lproj/InfoPlist.strings").read_text()
    assert '"CFBundleDisplayName" = "My \\"App\\"";' in strings
    assert '"Other" = "x";' in strings


def test_options_validation():
    assert SigningOptions.from_dict({}).is_default
    with pytest.raises(OptionsError):
        SigningOptions.from_dict({"bundle_id": "has space"})
    with pytest.raises(OptionsError):
        SigningOptions.from_dict({"nope": 1})
    with pytest.raises(OptionsError):
        SigningOptions.from_dict({"inject": ["../x.dylib"]})
    with pytest.raises(OptionsError):
        SigningOptions.from_dict({"zip_level": 12})
    opts = SigningOptions.from_dict({"version": "2.0", "remove_watch_apps": False})
    assert opts.summary() == ["Version: 2.0", "Remove watch apps: off"]


def test_app_id_mode_uses_app_id_as_bundle_ids(tmp_path):
    app = unpacked(tmp_path, sample_app_files())
    report = prepare(app, SigningOptions(bundle_id_mode="app_id"), team_id="TEAMID1234")
    assert plist(app)["CFBundleIdentifier"] == "com.example.demo.TEAMID1234"
    assert plist(app, "PlugIns/Share.appex")["CFBundleIdentifier"] == "com.example.demo.TEAMID1234.share"
    assert any("App ID" in n for n in report.notes)


def test_app_id_mode_and_custom_bundle_id_are_exclusive():
    with pytest.raises(OptionsError):
        SigningOptions.from_dict({"bundle_id_mode": "app_id", "bundle_id": "com.x"})
    with pytest.raises(OptionsError):
        SigningOptions.from_dict({"bundle_id_mode": "other"})


def test_remembered_options_skip_per_release_fields():
    opts = SigningOptions.from_dict({"version": "9", "icon": "a.png", "display_name": "X", "bundle_id_mode": "app_id"})
    remembered = opts.remembered()
    assert "version" not in remembered and "icon" not in remembered
    assert SigningOptions.from_dict(remembered).display_name == "X"
