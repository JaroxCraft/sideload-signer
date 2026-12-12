import tomllib
from pathlib import Path

from sideload_signer import __version__


def test_release_versions_match():
    assert tomllib.loads(Path("pyproject.toml").read_text())["project"]["version"] == __version__
