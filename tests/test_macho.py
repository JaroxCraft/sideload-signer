from sideload_signer.ipa.macho import inspect_macho

from builders import macho


def test_reads_entitlements_dylibs_and_encryption():
    data = macho(
        {"application-identifier": "T.com.x", "aps-environment": "production"},
        dylibs=("@rpath/Tweak.dylib", "/usr/lib/libz.dylib"),
        encrypted=True,
    )
    info = inspect_macho(data)
    assert info.is_macho
    assert info.entitlements["aps-environment"] == "production"
    assert info.dylibs == ["@rpath/Tweak.dylib", "/usr/lib/libz.dylib"]
    assert info.encrypted


def test_unsigned_binary_has_no_entitlements():
    info = inspect_macho(macho(None))
    assert info.is_macho and info.entitlements == {} and not info.encrypted


def test_garbage_is_not_macho():
    assert not inspect_macho(b"hello world, not a binary").is_macho
    assert not inspect_macho(b"").is_macho


def test_ignores_entitlement_plists_outside_the_signature():
    """Apps often embed their original entitlements as data; only the signature counts."""
    data = (
        macho({"application-identifier": "NEW.com.x"}) + b"<plist><dict><key>application-identifier</key>"
        b"<string>OLD.com.x</string></dict></plist>"
    )
    assert inspect_macho(data).entitlements["application-identifier"] == "NEW.com.x"
