---
title: Fix app groups
slug: docs/app-groups
description: Assign an app group by hand when widgets or notification previews stay empty.
---

An app and its extensions share data through an app group. If an extension is not in the right group, the app still runs, but widgets or notification previews may stay empty.

Apple's API can't assign groups, so you sometimes have to do it in the developer portal. Sideload Signer tells you when that is needed and shows the exact names.

## Assign the group

1. Open the app in Sideload Signer. The guide is called **Give … an app group** or **Let … see …'s data**.
2. Use its button to open the right App ID in the developer portal.
3. Find **App Groups** in the list, tick it if needed, then click **Configure** or **Edit**.
4. Tick the group named in the guide. Leave the other ticked groups as they are and click **Continue**.
5. Click **Save** and confirm.
6. Go back to Sideload Signer, press **Sign again** and install the new build.

Apple warns that existing profiles become invalid. That is expected, and Sideload Signer creates new ones when it signs again.

You only have to do this once for each App ID.

## Don't need the extension?

Press **Change and sign** and turn off the extension. The warning goes away and the rest of the app stays the same.
