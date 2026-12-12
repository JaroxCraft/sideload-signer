"""Compute GHCR tags for a main push or a stable Git release."""

import os
import re
import subprocess
import tomllib
from pathlib import Path

STABLE = re.compile(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")


def image_tags(ref: str, sha: str, existing: list[str]) -> list[str]:
    if ref == "refs/heads/main":
        return ["edge", f"sha-{sha[:12]}"]
    tag = ref.removeprefix("refs/tags/")
    if not ref.startswith("refs/tags/") or not (match := STABLE.fullmatch(tag)):
        raise ValueError("Expected main or a stable vMAJOR.MINOR.PATCH tag")
    version = tuple(map(int, match.groups()))
    releases = [tuple(map(int, m.groups())) for name in existing if (m := STABLE.fullmatch(name))]
    tags = [tag[1:]]
    # A maintenance release must not move a newer minor, major or latest backwards.
    for depth, alias in [(2, f"{version[0]}.{version[1]}"), (1, str(version[0])), (0, "latest")]:
        if not any(v > version and v[:depth] == version[:depth] for v in releases):
            tags.append(alias)
    return tags


if __name__ == "__main__":
    existing = subprocess.check_output(["git", "tag", "--list"], text=True).splitlines()
    tags = image_tags(os.environ["GITHUB_REF"], os.environ["GITHUB_SHA"], existing)
    if tags[0] != "edge":
        package_version = tomllib.loads(Path("pyproject.toml").read_text())["project"]["version"]
        if tags[0] != package_version:
            raise SystemExit(f"Release {tags[0]} does not match pyproject.toml ({package_version})")
    image = "ghcr.io/" + os.environ["GITHUB_REPOSITORY"].lower()
    with Path(os.environ["GITHUB_OUTPUT"]).open("a") as output:
        print("tags=" + ",".join(f"{image}:{tag}" for tag in tags), file=output)
        print("version=" + tags[0], file=output)
