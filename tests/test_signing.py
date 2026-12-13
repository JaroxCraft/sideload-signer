from types import SimpleNamespace
from unittest.mock import Mock

import pytest

from sideload_signer.apple.api import AppStoreConnectError
from sideload_signer.apple.provisioning import (
    LONGEST_PROFILE_NAME,
    MANAGED_PROFILE_PREFIX,
    PROFILE_TYPE,
    Provisioner,
    app_id_identifier,
)
from sideload_signer.pipeline import choose_primary_app_group
from sideload_signer.signing.verify import verify_signed

from builders import ipa, macho, profile

TEAM = "TEAMID1234"


def test_app_id_identifier_follows_sideloadly_scheme():
    assert app_id_identifier(TEAM, "com.a", "com.a") == "com.a.TEAMID1234"
    assert app_id_identifier(TEAM, "com.a", "com.a.share") == "com.a.TEAMID1234.share"
    assert app_id_identifier(TEAM, "com.a", "org.b.x") == "org.b.x.TEAMID1234"


def test_app_id_identifier_in_app_id_mode():
    main = "com.a.TEAMID1234"
    assert app_id_identifier(TEAM, main, main) == main
    assert app_id_identifier(TEAM, main, "com.a.TEAMID1234.share") == "com.a.TEAMID1234.share"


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


def test_group_mismatch_is_flagged_only_with_redirect(tmp_path):
    path = signed_ipa(tmp_path, ext_groups=["group.b"])
    assert not verify_signed(path, redirects_app_groups=False).bundles[1].main_app_group_if_different
    report = verify_signed(path, redirects_app_groups=True)
    assert report.ok
    assert report.bundles[1].main_app_group_if_different == "group.a"
    assert report.to_dict()["bundles"][1]["app_group_differs_from"] == "group.a"  # saved under the old name


def test_verify_accepts_app_id_mode(tmp_path):
    """Bundle IDs that already are App IDs (App ID mode) must verify too."""
    from builders import info_plist

    app = "Payload/Demo.app/"
    bid = f"com.example.demo.{TEAM}"
    files = {
        app + "Info.plist": info_plist(bid, "Demo"),
        app + "Demo": macho({"application-identifier": f"{TEAM}.{bid}", "aps-environment": "production"}),
        app + "embedded.mobileprovision": profile(f"{TEAM}.{bid}"),
    }
    path = tmp_path / "s.ipa"
    path.write_bytes(ipa(files))
    assert verify_signed(path, False).ok


def test_fix_guides_are_specific():
    from sideload_signer.signing.fixes import group_missing, group_not_shared

    fix = group_not_shared("Spotify", "PlugIns/WidgetExtension.appex", "com.s.T.widget", "RES1", "group.w", "group.n")
    assert fix.title == "Let WidgetExtension see Spotify's data"
    assert "RES1" in fix.link
    assert any("group.n" in step for step in fix.steps)
    assert "untick WidgetExtension" in fix.alternative
    assert group_missing("App", "", "com.a.T", "R", "group.a").alternative == ""


class FakeAppleAccount:
    """Answers the profile questions the provisioner asks, and remembers which profiles it was asked about."""

    def __init__(self, profiles, certificates_of, devices_of):
        self.profiles, self.certificates_of, self.devices_of = profiles, certificates_of, devices_of
        self.asked_about, self.deleted = [], []

    def certificates(self):
        return [{"id": "CERT", "attributes": {"serialNumber": "00AB"}}]

    def bundle_id_profiles(self, bundle_id):
        return self.profiles

    def profile_certificate_ids(self, profile_id):
        self.asked_about.append((profile_id, "certificates"))
        return self.certificates_of[profile_id]

    def profile_device_ids(self, profile_id):
        self.asked_about.append((profile_id, "devices"))
        return self.devices_of[profile_id]

    def delete_profile(self, profile_id):
        self.deleted.append(profile_id)


def _profile(profile_id, kind=PROFILE_TYPE, state="ACTIVE", expires="2030-01-01"):
    name = f"{MANAGED_PROFILE_PREFIX} {profile_id}"
    attributes = {"profileType": kind, "profileState": state, "expirationDate": expires, "name": name}
    return {"id": profile_id, "attributes": attributes}


def test_reuses_a_matching_profile_and_only_asks_apple_about_promising_ones(tmp_path):
    account = FakeAppleAccount(
        profiles=[
            _profile("expired", state="INVALID"),
            _profile("development", kind="IOS_APP_DEVELOPMENT"),
            _profile("other-certificate"),
            _profile("missing-device"),
            _profile("good"),
        ],
        certificates_of={"other-certificate": {"OTHER"}, "missing-device": {"CERT"}, "good": {"CERT"}},
        devices_of={"missing-device": {"PHONE"}, "good": {"PHONE", "TABLET"}},
    )
    provisioner = Provisioner(account, SimpleNamespace(serial_hex="ab", team_id=TEAM), tmp_path)
    app_id = {"id": "APPID"}

    profile, created = provisioner._find_or_create_profile(app_id, "com.a", {"PHONE", "TABLET"}, say=print)

    assert (profile["id"], created) == ("good", False)
    assert account.asked_about == [
        ("other-certificate", "certificates"),
        ("missing-device", "certificates"),
        ("missing-device", "devices"),
        ("good", "certificates"),
        ("good", "devices"),
    ]
    assert account.deleted == ["expired", "development", "other-certificate", "missing-device"]


def test_duplicate_profile_names_retry_with_unique_name_before_cleanup(tmp_path):
    identifier = "com.spotify.client.TEAM.widgetnowplaying" + "x" * 100
    name = f"{MANAGED_PROFILE_PREFIX} {identifier}"[:LONGEST_PROFILE_NAME]
    old = [_profile(key, state="INVALID") for key in ("one", "two")]
    for stale in old:
        stale["attributes"]["name"] = name
    manual = _profile("manual", state="INVALID")
    manual["attributes"]["name"] = "My own profile"
    account = FakeAppleAccount([*old, manual], {}, {})
    duplicate = AppStoreConnectError(409, f"Multiple profiles found with the name '{name}'.")
    account.create_profile = Mock(side_effect=[duplicate, _profile("new")])
    provisioner = Provisioner(account, SimpleNamespace(serial_hex="ab", team_id=TEAM), tmp_path)

    profile, created = provisioner._find_or_create_profile({"id": "APPID"}, identifier, {"PHONE"}, say=print)

    first, retry = account.create_profile.call_args_list
    assert first.args == (name, PROFILE_TYPE, "APPID", "CERT", ["PHONE"])
    assert retry.args[1:] == first.args[1:]
    assert retry.args[0].startswith(f"{MANAGED_PROFILE_PREFIX} com.spotify.client.")
    assert retry.args[0] != name
    assert len(retry.args[0]) <= LONGEST_PROFILE_NAME
    assert (profile["id"], created) == ("new", True)
    assert account.deleted == ["one", "two"]


@pytest.mark.parametrize("duplicate", [False, True])
def test_failed_profile_creation_preserves_existing_profiles(tmp_path, duplicate):
    account = FakeAppleAccount([_profile("old", state="INVALID")], {}, {})
    error = AppStoreConnectError(409, "Invalid certificate")
    conflict = AppStoreConnectError(409, "Multiple profiles found with the name 'sideload-signer com.a'.")
    account.create_profile = Mock(side_effect=[conflict, error] if duplicate else [error])
    provisioner = Provisioner(account, SimpleNamespace(serial_hex="ab", team_id=TEAM), tmp_path)

    with pytest.raises(AppStoreConnectError, match="Invalid certificate"):
        provisioner._find_or_create_profile({"id": "APPID"}, "com.a", {"PHONE"}, say=print)
    assert account.create_profile.call_count == (2 if duplicate else 1)
    assert account.deleted == []
