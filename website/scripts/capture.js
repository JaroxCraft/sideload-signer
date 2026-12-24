// Draws the page it runs in as SVG: boxes, borders, icons and text at the places where the browser puts them.
// The pictures of the app in src/assets/app/ come from it, see CONTRIBUTING.md. Run once with a light and once
// with a dark scheme; merge() joins both, so one picture fits both themes.

/** `area` is what to show, in CSS pixels of the page. Pictures become `<image href="{name}">` by their file name. */
export function draw(area) {
  const shapes = [];
  const round = (value) => Math.round(value * 100) / 100;
  const canvas = document.createElement("canvas").getContext("2d");
  const visible = (color) => color !== "transparent" && !/, 0\)$/.test(color);
  // Brackets mark the colours for merge(), so those in a text are written differently.
  const escape = (text) => text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/\[/g, "&#91;");
  const box = (rect, radius, paint) =>
    `<rect x="${round(rect.x)}" y="${round(rect.y)}" width="${round(rect.width)}" height="${round(rect.height)}"${radius ? ` rx="${round(Math.min(radius, rect.width / 2, rect.height / 2))}"` : ""} ${paint}/>`;
  const place = (rect) => ({
    x: rect.x + scrollX - area.x,
    y: rect.y + scrollY - area.y,
    width: rect.width,
    height: rect.height,
  });
  const outside = (rect) =>
    rect.width <= 0 ||
    rect.height <= 0 ||
    rect.x >= area.width ||
    rect.y >= area.height ||
    rect.x + rect.width <= 0 ||
    rect.y + rect.height <= 0;

  const write = (text, rect, style, color = style.color) => {
    if (!text.trim() || outside(rect)) return;
    const size = parseFloat(style.fontSize);
    canvas.font = `${style.fontWeight} ${size}px ${style.fontFamily}`;
    const { fontBoundingBoxAscent: up, fontBoundingBoxDescent: down } = canvas.measureText("x");
    const baseline = rect.y + (rect.height - up - down) / 2 + up;
    const spacing = style.letterSpacing === "normal" ? "" : ` letter-spacing="${round(parseFloat(style.letterSpacing))}"`;
    shapes.push(
      `<text x="${round(rect.x)}" y="${round(baseline)}" font-size="${size}" font-weight="${style.fontWeight}"${spacing} fill="[${color}]">${escape(text.trim())}</text>`,
    );
  };

  const walk = (element) => {
    const style = getComputedStyle(element);
    if (!element.checkVisibility({ contentVisibilityAuto: true, opacityProperty: true, visibilityProperty: true })) return;
    const rect = place(element.getBoundingClientRect());
    const hidden = outside(rect);
    const radius = parseFloat(style.borderTopLeftRadius) || 0;
    if (element.localName === "svg") {
      // A check mark that is not drawn yet has its line moved out of sight.
      if (hidden || [...element.children].some((part) => parseFloat(getComputedStyle(part).strokeDashoffset))) return;
      if (visible(style.backgroundColor)) shapes.push(box(rect, radius, `fill="[${style.backgroundColor}]"`));
      const copy = element.cloneNode(true);
      for (const name of ["class", "aria-hidden", "xmlns", "role", "aria-label"]) copy.removeAttribute(name);
      for (const name of ["x", "y", "width", "height"]) copy.setAttribute(name, round(rect[name]));
      copy.setAttribute("fill", style.fill === "none" ? "none" : `[${style.fill}]`);
      if (style.stroke !== "none") {
        copy.setAttribute("stroke", `[${style.stroke}]`);
        copy.setAttribute("stroke-width", parseFloat(style.strokeWidth));
        copy.setAttribute("stroke-linecap", style.strokeLinecap);
        copy.setAttribute("stroke-linejoin", style.strokeLinejoin);
      }
      shapes.push(copy.outerHTML.replace(/ xmlns="[^"]*"/g, ""));
      return;
    }
    if (!hidden) {
      if (visible(style.backgroundColor)) shapes.push(box(rect, radius, `fill="[${style.backgroundColor}]"`));
      const width = parseFloat(style.borderTopWidth);
      const sides = ["Top", "Right", "Bottom", "Left"].filter(
        (side) => parseFloat(style[`border${side}Width`]) && visible(style[`border${side}Color`]),
      );
      if (sides.length === 4) {
        const inner = {
          x: rect.x + width / 2,
          y: rect.y + width / 2,
          width: rect.width - width,
          height: rect.height - width,
        };
        // The ring around a running step: a part of it has another colour, and it turns.
        if (style.borderRightColor !== style.borderTopColor) {
          const [x, y, r] = [inner.x + inner.width / 2, inner.y + inner.height / 2, inner.width / 2].map(round);
          const ring = (color, more) =>
            `<circle cx="${x}" cy="${y}" r="${r}" fill="none" stroke="[${color}]" stroke-width="${width}"${more}/>`;
          const part = round(r * Math.PI * 1.5);
          shapes.push(ring(style.borderRightColor, ""), ring(style.borderTopColor, ` class="turn" stroke-dasharray="${part} 99"`));
          for (const node of element.children) walk(node);
          return;
        }
        const dash = style.borderTopStyle === "dashed" ? ` stroke-dasharray="${width * 3} ${width * 2}"` : "";
        shapes.push(
          box(inner, radius - width / 2, `fill="none" stroke="[${style.borderTopColor}]" stroke-width="${width}"${dash}`),
        );
      } else {
        for (const side of sides) {
          const thick = parseFloat(style[`border${side}Width`]);
          const line = { ...rect };
          if (side === "Top" || side === "Bottom") line.height = thick;
          else line.width = thick;
          if (side === "Bottom") line.y += rect.height - thick;
          if (side === "Right") line.x += rect.width - thick;
          shapes.push(box(line, 0, `fill="[${style[`border${side}Color`]}]"`));
        }
      }
    }
    if (element.localName === "img") {
      const name = new URL(element.src).pathname.split("/").pop();
      if (!hidden)
        shapes.push(
          `<image href="{${name}}" x="${round(rect.x)}" y="${round(rect.y)}" width="${round(rect.width)}" height="${round(rect.height)}" style="clip-path:inset(0 round ${style.borderTopLeftRadius})"/>`,
        );
      return;
    }
    if (element.localName === "input" && element.type === "radio") {
      const middle = `cx="${round(rect.x + rect.width / 2)}" cy="${round(rect.y + rect.height / 2)}"`;
      const paint = element.checked ? "#ff6a2b" : `[${style.color}]`;
      shapes.push(`<circle ${middle} r="${round(rect.width / 2 - 1)}" fill="none" stroke="${paint}" stroke-width="1.5"/>`);
      if (element.checked) shapes.push(`<circle ${middle} r="${round(rect.width / 4)}" fill="${paint}"/>`);
      return;
    }
    if (element.localName === "input" && element.value + element.placeholder) {
      const inside = { ...rect, x: rect.x + parseFloat(style.paddingLeft) + parseFloat(style.borderLeftWidth) };
      const color = element.value ? style.color : getComputedStyle(element, "::placeholder").color;
      write(element.value || element.placeholder, inside, style, color);
      return;
    }
    if (element.localName === "progress") {
      // Browsers do not tell the colour of the bar, so something with the same colour is asked.
      const probe = document.body.appendChild(document.createElement("i"));
      probe.style.color = style.getPropertyValue("--bar") || "var(--accent)";
      const done = { ...rect, width: (rect.width * element.value) / element.max };
      shapes.push(box(done, radius, `fill="[${getComputedStyle(probe).color}]"`));
      probe.remove();
      return;
    }
    for (const node of element.childNodes) {
      if (node.nodeType === Node.ELEMENT_NODE) walk(node);
      if (node.nodeType !== Node.TEXT_NODE || !node.data.trim()) continue;
      // One piece of text for each line the browser broke it into.
      let line = null;
      const range = document.createRange();
      for (let index = 0; index <= node.data.length; index++) {
        let glyph;
        if (index < node.data.length) {
          range.setStart(node, index);
          range.setEnd(node, index + 1);
          glyph = range.getClientRects()[0];
          if (!glyph?.width) continue;
        }
        if (line && (!glyph || Math.abs(glyph.top - line.top) > 2)) {
          write(line.text, place(new DOMRect(line.left, line.top, line.right - line.left, line.height)), style);
          line = null;
        }
        if (!glyph) break;
        // A break falls on a space, which would move the line.
        if (!line && !node.data[index].trim()) continue;
        line ??= { text: "", left: glyph.left, top: glyph.top, height: glyph.height };
        line.text += node.data[index];
        line.right = glyph.right;
      }
    }
  };
  walk(document.body);
  return shapes.join("\n");
}

/** The same picture from both schemes. Colours that differ follow the theme of the page. */
export function merge(light, dark, { width, height }) {
  const split = (text) => text.split(/\[([^\]]+)\]/);
  const hex = (color) => {
    const [red, green, blue, alpha = "1"] = color.match(/[\d.]+/g);
    const text = "#" + [red, green, blue].map((part) => Math.round(part).toString(16).padStart(2, "0")).join("");
    return alpha === "1" ? text : text + Math.round(alpha * 255).toString(16).padStart(2, "0");
  };
  const [first, second] = [split(light), split(dark)];
  if (first.length !== second.length) throw new Error("The two schemes show different things");
  const colors = new Map();
  const body = first
    .map((part, index) => {
      if (index % 2 === 0) return part;
      const [day, night] = [hex(part), hex(second[index])];
      if (day === night) return day;
      const key = `${day},${night}`;
      if (!colors.has(key)) colors.set(key, key);
      return `light-dark(${key})`;
    })
    .join("")
    // light-dark() only works in styles, not in attributes.
    .replace(/<(\w+)([^>]*?)(\s*\/?)>/g, (tag, name, attributes, end) => {
      const styles = [];
      const rest = attributes.replace(/ (fill|stroke)="(light-dark\([^"]*\))"/g, (_, property, value) => {
        styles.push(`${property}:${value}`);
        return "";
      });
      return styles.length ? `<${name}${rest} style="${styles.join(";")}"${end}>` : tag;
    });
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${width} ${height}">\n${body}\n</svg>\n`;
}
