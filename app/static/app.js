// Upload with progress, then poll the signing job until it finishes.
const file = document.getElementById("file");
const go = document.getElementById("go");
const bar = document.getElementById("bar");
const box = document.getElementById("job");

file.addEventListener("change", () => {
  go.disabled = !file.files.length;
});

go.addEventListener("click", () => {
  const f = file.files[0];
  if (!f) return;
  go.disabled = file.disabled = true;
  bar.hidden = false;
  box.hidden = false;
  box.textContent = "Lade hoch …";
  const xhr = new XMLHttpRequest();
  xhr.open("POST", "/upload");
  xhr.setRequestHeader("Content-Type", "application/octet-stream");
  xhr.setRequestHeader("X-Filename", encodeURIComponent(f.name));
  xhr.upload.onprogress = (e) => {
    if (e.lengthComputable) bar.value = (e.loaded / e.total) * 100;
  };
  xhr.onload = () => {
    if (xhr.status !== 200) {
      box.textContent = "Upload fehlgeschlagen: " + xhr.responseText;
      reset();
      return;
    }
    poll(JSON.parse(xhr.responseText).job);
  };
  xhr.onerror = () => {
    box.textContent = "Upload fehlgeschlagen (Verbindung)";
    reset();
  };
  xhr.send(f);
});

function reset() {
  go.disabled = false;
  file.disabled = false;
}

async function poll(id) {
  const r = await fetch("/api/jobs/" + id);
  const j = await r.json();
  const labels = {
    wartet: "Wartet …",
    läuft: "Signiere …",
    fertig: "Fertig",
    fehler: "Fehler",
  };
  box.innerHTML = "";
  const head = document.createElement("div");
  head.className = "state";
  head.textContent = labels[j.state] || j.state;
  box.append(head, document.createTextNode(j.log.join("\n")));
  for (const w of j.warnings) {
    const p = document.createElement("p");
    p.className = "warn";
    p.textContent = w;
    box.append(p);
  }
  if (j.state === "fertig") {
    setTimeout(() => location.reload(), 1500);
    return;
  }
  if (j.state === "fehler") {
    reset();
    return;
  }
  setTimeout(() => poll(id), 2000);
}
