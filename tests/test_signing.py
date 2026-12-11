from sideload_signer.apple.provisioning import app_id_identifier
from sideload_signer.pipeline import choose_primary_app_group
from sideload_signer.signing.verify import verify_signed

from builders import ipa, macho, profile

TEAM = "TEAMID1234"


def test_app_id_identifier_follows_sideloadly_scheme():
    assert app_id_identifier(TEAM, "com.a", "com.a") == "com.a.TEAMID1234"
    assert app_id_identifier(TEAM, "com.a", "com.a.share") == "com.a.TEAMID1234.share"
    assert app_id_identifier(TEAM, "com.a", "org.b.x") == "org.b.x.TEAMID1234"


def test_primary_group_prefers_the_group_most_bundles_share():
    # Spotify-like: the app has two groups, the notification extensions only one of them.
    main = ["group.com.spotify.client.widget", "group.com.spotify.client.notification"]
    groups = {
        "": main,
        "PlugIns/N.appex": ["group.com.spotify.client.notification"],
        "PlugIns/C.appex": ["group.com.spotify.client.notification"],
        "PlugIns/W.appex": ["group.com.spotify.client.widget"],
    }
    assert choose_primary_app_group(main, groups, "com.spotify.client") == "group.com.spotify.client.notification"


def test_primary_group_tie_prefers_bundle_id_prefix():
    main = ["group.com.facebook.family", "group.com.burbn.instagram"]
    groups = {"": main, "PlugIns/N.appex": main}
    assert choose_primary_app_group(main, groups, "com.burbn.instagram") == "group.com.burbn.instagram"


def test_primary_group_empty_without_groups():
    assert choose_primary_app_group([], {"": []}, "com.x") == ""


def signed_ipa(tmp_path, ext_app_id=None, ext_profile_id=None, ext_groups=None):
    app = "Payload/Demo.app/"
    from builders import info_plist

    files = {
        app + "Info.plist": info_plist("com.example.demo", "Demo"),
        app + "Demo": macho(
            {
                "application-identifier": f"{TEAM}.com.example.demo.{TEAM}",
                "aps-environment": "production",
                "com.apple.security.application-groups": ["group.a"],
            }
        ),
        app + "embedded.mobileprovision": profile(f"{TEAM}.com.example.demo.{TEAM}"),
        app + "PlugIns/S.appex/Info.plist": info_plist("com.example.demo.share", "S"),
        app + "PlugIns/S.appex/S": macho(
            {
                "application-identifier": ext_app_id or f"{TEAM}.com.example.demo.{TEAM}.share",
                "com.apple.security.application-groups": ext_groups or ["group.a"],
            }
        ),
        app + "PlugIns/S.appex/embedded.mobileprovision": profile(
            ext_profile_id or f"{TEAM}.com.example.demo.{TEAM}.share"
        ),
    }
    path = tmp_path / "signed.ipa"
    path.write_bytes(ipa(files))
    return path


def test_verify_accepts_consistent_signature(tmp_path):
    report = verify_signed(signed_ipa(tmp_path), redirects_app_groups=True)
    assert report.ok, report.to_dict()
    assert report.bundles[0].aps_environment == "production"
    assert not report.warnings


def test_verify_flags_profile_mismatch(tmp_path):
    report = verify_signed(signed_ipa(tmp_path, ext_profile_id=f"{TEAM}.com.example.demo.{TEAM}"), False)
    assert not report.ok
    assert [b.relpath for b in report.failed_bundles] == ["PlugIns/S.appex"]


def test_verify_flags_app_id_of_other_bundle(tmp_path):
    other = f"{TEAM}.com.example.demo.{TEAM}"
    report = verify_signed(signed_ipa(tmp_path, ext_app_id=other, ext_profile_id=other), False)
    assert "does not belong" in report.failed_bundles[0].errors[0]


def test_group_mismatch_is_only_a_warning_and_only_with_redirect(tmp_path):
    path = signed_ipa(tmp_path, ext_groups=["group.b"])
    assert verify_signed(path, redirects_app_groups=False).warnings == []
    report = verify_signed(path, redirects_app_groups=True)
    assert report.ok and len(report.warnings) == 1
