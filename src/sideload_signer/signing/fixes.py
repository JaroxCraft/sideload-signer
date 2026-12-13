"""Step-by-step fix instructions for problems the service cannot solve on its own.

Apple's API cannot assign app groups to App IDs, so a few things need one visit to the developer
portal. Each :class:`Fix` is rendered as a numbered guide with a direct link. Step texts may contain
``**bold**`` markers; everything else is plain text.
"""

from __future__ import annotations

from dataclasses import asdict, dataclass, field
from pathlib import PurePosixPath
from typing import Any

PORTAL_APP_ID = "https://developer.apple.com/account/resources/identifiers/bundleId/edit/{resource}"


@dataclass(slots=True)
class Fix:
    """A numbered guide shown to the user for something only they can change in Apple's developer portal."""

    key: str  # stable identifier, used to avoid duplicates
    title: str
    problem: str
    steps: list[str]
    link: str = ""
    link_label: str = ""
    alternative: str = ""
    extra: dict[str, Any] = field(default_factory=dict)

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)


def extension_name(relpath: str) -> str:
    """``PlugIns/Widget.appex`` → ``Widget``."""
    return PurePosixPath(relpath).stem or relpath


def _app_group_steps(app_id: str, group: str, already_enabled: bool) -> list[str]:
    """The clicks needed in Apple's developer portal to give an App ID the right app group."""
    open_step = f"Open the App ID **{app_id}** in the Apple developer portal with the button below (log in if asked)."
    if already_enabled:
        capability = (
            "In the list of capabilities, find **App Groups**. It is already ticked. Click **Edit** next to it "
            "(on some accounts the button is called **Configure**)."
        )
    else:
        capability = (
            "In the list of capabilities, find **App Groups**, tick its checkbox, then click **Configure** next to it."
        )
    return [
        open_step,
        capability,
        f"In the window that opens, tick **{group}**. Leave every group that is already ticked as it is. "
        "Click **Continue**.",
        "Click **Save** at the top right of the page. Apple asks to confirm that profiles will be regenerated: "
        "click **Confirm**. (This is expected; Sideload Signer creates the new profile for you.)",
        "Come back here and press **Sign again** on the app's page (or upload the IPA again). "
        "Then install the new version on your iPhone.",
    ]


def group_not_shared(app_name: str, relpath: str, app_id: str, resource: str, ext_group: str, app_group: str) -> Fix:
    """Instructions for when an extension cannot see the app's shared data."""
    name = extension_name(relpath)
    return Fix(
        key=f"group-shared:{relpath}",
        title=f"Let {name} see {app_name}'s data",
        problem=(
            f"{app_name} and its extension {name} are in different app groups: the app uses {app_group}, "
            f"the extension only has {ext_group}. This app contains a tweak that moves all shared data into "
            "one app group, so the extension looks in the wrong place and shows nothing (for example empty "
            "widgets or notification previews). Everything else in the app works."
        ),
        steps=_app_group_steps(app_id, app_group, already_enabled=True),
        link=PORTAL_APP_ID.format(resource=resource),
        link_label=f"Open {name}'s App ID",
        alternative=(
            f"Don't need {name}? Press **Sign again with options**, untick {name} under Extensions and sign. "
            "The warning disappears and nothing else changes."
        ),
        extra={"group": app_group, "app_id": app_id},
    )


def group_missing(app_name: str, relpath: str, app_id: str, resource: str, group: str) -> Fix:
    """Instructions for when a part of the app needs an app group that its App ID lacks."""
    name = extension_name(relpath) if relpath else app_name
    who = f"The extension {name}" if relpath else app_name
    return Fix(
        key=f"group-missing:{relpath}",
        title=f"Give {name} an app group",
        problem=(
            f"{who} wants to share data through an app group, but its App ID {app_id} has none. Apple's API "
            "cannot assign app groups, so this needs one change in the developer portal. Until then this part "
            "of the app cannot save or read shared data."
        ),
        steps=_app_group_steps(app_id, group or "the app group that ends with your Team ID", already_enabled=False),
        link=PORTAL_APP_ID.format(resource=resource),
        link_label=f"Open {name}'s App ID",
        alternative=(
            f"Don't need {name}? Press **Sign again with options**, untick it under Extensions and sign."
            if relpath
            else ""
        ),
        extra={"group": group, "app_id": app_id},
    )
