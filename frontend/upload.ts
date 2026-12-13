// Dashboard upload: drag & drop, live speed and ETA, then hand over to the job page.
"use strict";

(() => {
  const zone = document.getElementById("dropzone")!;
  const input = document.querySelector<HTMLInputElement>("#file")!;
  if (!zone || !input) return;
  const box = document.getElementById("upload-progress")!;
  const errorBox = document.getElementById("upload-error")!;
  const bar = document.getElementById("upload-bar")!;
  const label = document.getElementById("upload-name")!;
  const bytesEl = document.getElementById("upload-bytes")!;
  const speedEl = document.getElementById("upload-speed")!;
  const etaEl = document.getElementById("upload-eta")!;
  const cancel = document.getElementById("upload-cancel")!;
  let xhr: XMLHttpRequest | null = null;

  // Re-signing can produce several builds with identical version numbers on the same day.
  const signedAt = new Intl.DateTimeFormat("en-GB", {
    day: "numeric",
    month: "short",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
  document.querySelectorAll<HTMLElement>("[data-signed]").forEach((stamp) => {
    stamp.textContent = signedAt.format(Number(stamp.dataset.signed) * 1000);
  });

  // The whole card is a drop target and clickable; the button inside gives keyboard access.
  zone.addEventListener("click", (event) => {
    if (!xhr && event.target !== input) input.click();
  });
  zone.addEventListener("dragover", (e) => {
    e.preventDefault();
    zone.classList.add("drag");
  });
  zone.addEventListener("dragleave", (event) => {
    if (!zone.contains(event.relatedTarget as Node | null))
      zone.classList.remove("drag");
  });
  zone.addEventListener("drop", (e) => {
    e.preventDefault();
    zone.classList.remove("drag");
    if (e.dataTransfer?.files.length) start(e.dataTransfer.files[0]);
  });
  input.addEventListener(
    "change",
    () => input.files?.length && start(input.files[0]),
  );
  cancel.addEventListener("click", () => xhr && xhr.abort());

  function start(file: File) {
    if (xhr) return;
    errorBox.hidden = true;
    if (!file.name.toLowerCase().endsWith(".ipa"))
      return fail("Please choose an .ipa file.");
    box.hidden = false;
    zone.hidden = true;
    label.textContent = file.name;

    // Exponentially smoothed speed so the ETA does not jump around.
    let speed = 0,
      lastLoaded = 0,
      lastTime = performance.now();
    const startTime = lastTime;
    const request = new XMLHttpRequest();
    xhr = request;
    const url = `/api/uploads?filename=${encodeURIComponent(file.name)}&review=1`;
    xhr.open("POST", url);
    xhr.setRequestHeader("X-Requested-With", "sideload-signer");
    xhr.setRequestHeader("Content-Type", "application/octet-stream");
    xhr.upload.onprogress = (e) => {
      if (!e.lengthComputable) return;
      const now = performance.now();
      const dt = (now - lastTime) / 1000;
      if (dt >= 0.25) {
        const instant = (e.loaded - lastLoaded) / dt;
        speed = speed ? speed * 0.7 + instant * 0.3 : instant;
        lastLoaded = e.loaded;
        lastTime = now;
      }
      const pct = (e.loaded / e.total) * 100;
      bar.style.setProperty("--p", String(e.loaded / e.total));
      bytesEl.textContent = `${Format.bytes(e.loaded)} of ${Format.bytes(e.total)} (${pct.toFixed(0)}%)`;
      speedEl.textContent = speed ? Format.bytes(speed) + "/s" : "";
      etaEl.textContent =
        speed && e.loaded < e.total
          ? Format.duration((e.total - e.loaded) / speed) + " left"
          : "Processing";
    };
    xhr.onload = () => {
      const avg = file.size / ((performance.now() - startTime) / 1000);
      speedEl.textContent = "average " + Format.bytes(avg) + "/s";
      if (request.status === 200) {
        const data = JSON.parse(request.responseText);
        location.href = data.url;
      } else {
        let msg = request.responseText;
        try {
          msg = JSON.parse(msg).detail;
        } catch (_) {
          /* plain text */
        }
        fail(msg || `Upload failed (${request.status})`);
      }
    };
    xhr.onerror = () => fail("The connection was interrupted.");
    xhr.onabort = () => fail("Upload cancelled.");
    xhr.send(file);
  }

  function fail(message: string) {
    xhr = null;
    box.hidden = true;
    zone.hidden = false;
    input.value = "";
    errorBox.textContent = message;
    errorBox.hidden = false;
  }
})();
