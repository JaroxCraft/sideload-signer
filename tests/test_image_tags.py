import pytest
from image_tags import image_tags


def test_release_versions_match():
    import tomllib
    from pathlib import Path

    from sideload_signer import __version__

    assert tomllib.loads(Path("pyproject.toml").read_text())["project"]["version"] == __version__


def test_main_never_publishes_latest():
    assert image_tags("refs/heads/main", "123456789abcdef", []) == ["edge", "sha-123456789abc"]


def test_release_aliases():
    ref = "refs/tags/v2.3.1"
    assert image_tags(ref, "", ["v2.3.1", "v2.3.0", "v3.0.0-rc.1"]) == ["2.3.1", "2.3", "2", "latest"]
    assert image_tags(ref, "", ["v3.0.0"]) == ["2.3.1", "2.3", "2"]
    assert image_tags(ref, "", ["v2.10.0"]) == ["2.3.1", "2.3"]
    assert image_tags(ref, "", ["v2.3.2"]) == ["2.3.1"]


@pytest.mark.parametrize("ref", ["refs/heads/v1.2.3", "refs/tags/v1.2", "refs/tags/v1.2.3-rc.1", "refs/tags/v01.2.3"])
def test_invalid_refs_do_not_publish(ref):
    with pytest.raises(ValueError):
        image_tags(ref, "", [])
