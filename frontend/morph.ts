// Turns one piece of the page into a newer version of itself. What stays the same is left alone, so
// progress bars and check marks move to their new state instead of being drawn anew.

export function morph(current: Node, next: Node) {
  if (current instanceof Element && next instanceof Element) {
    for (const { name } of [...current.attributes]) if (!next.hasAttribute(name)) current.removeAttribute(name);
    for (const { name, value } of next.attributes)
      if (current.getAttribute(name) !== value) current.setAttribute(name, value);
  } else if (current.nodeValue !== next.nodeValue) current.nodeValue = next.nodeValue;

  const wanted = [...next.childNodes];
  wanted.forEach((child, index) => {
    const existing = current.childNodes[index];
    if (!existing) current.appendChild(child);
    else if (existing.nodeName !== child.nodeName) existing.replaceWith(child);
    else morph(existing, child);
  });
  while (current.childNodes.length > wanted.length) current.lastChild!.remove();
}

/** The same for what is inside an element, from HTML. */
export function morphInside(element: Element, html: string) {
  const next = element.cloneNode() as Element;
  next.innerHTML = html;
  morph(element, next);
}
