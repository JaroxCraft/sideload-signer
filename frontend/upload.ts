// Dashboard upload: drag & drop, live speed and ETA, then hand over to the job page.
"use strict";

(() => {
  const zone = document.getElementById("dropzone")!;
  const input = document.querySelector<HTMLInputElement>("#file")!;
  if (!zone || !input) return;
  const progressBox = document.getElementById("upload-progress")!;
  const errorBox = document.getElementById("upload-error")!;
  const bar = document.getElementById("upload-bar")!;
  const fileNameText = document.getElementById("upload-name")!;
  const bytesText = document.getElementById("upload-bytes")!;
  const speedText = document.getElementById("upload-speed")!;
  const timeLeftText = document.getElementById("upload-eta")!;
  const cancelButton = document.getElementById("upload-cancel")!;
  let uploadRequest: XMLHttpRequest | null = null; // the upload in progress, if any

  // The speed shown is smoothed: mostly the previous value, a little of the newest measurement.
  const SPEED_SMOOTHING = 0.7;
  const SECONDS_BETWEEN_SPEED_SAMPLES = 0.25;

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
    if (!uploadRequest && event.target !== input) input.click();
  });
  zone.addEventListener("dragover", (event) => {
    event.preventDefault();
    zone.classList.add("drag");
  });
  zone.addEventListener("dragleave", (event) => {
    if (!zone.contains(event.relatedTarget as Node | null))
      zone.classList.remove("drag");
  });
  zone.addEventListener("drop", (event) => {
    event.preventDefault();
    zone.classList.remove("drag");
    if (event.dataTransfer?.files.length) start(event.dataTransfer.files[0]);
  });
  input.addEventListener(
    "change",
    () => input.files?.length && start(input.files[0]),
  );
  cancelButton.addEventListener(
    "click",
    () => uploadRequest && uploadRequest.abort(),
  );

  // Send the file to the server, showing the progress as it goes.
  function start(file: File) {
    if (uploadRequest) return;
    errorBox.hidden = true;
    if (!file.name.toLowerCase().endsWith(".ipa"))
      return fail("Please choose an .ipa file.");
    progressBox.hidden = false;
    zone.hidden = true;
    fileNameText.textContent = file.name;

    const startTime = performance.now();
    const measureSpeed = makeSpeedMeter(startTime);
    const request = new XMLHttpRequest();
    uploadRequest = request;
    const url = `/api/uploads?filename=${encodeURIComponent(file.name)}&review=1`;
    request.open("POST", url);
    request.setRequestHeader("X-Requested-With", "sideload-signer");
    request.setRequestHeader("Content-Type", "application/octet-stream");
    request.upload.onprogress = (event) => {
      if (!event.lengthComputable) return;
      showProgress(event.loaded, event.total, measureSpeed(event.loaded));
    };
    request.onload = () => whenServerAnswers(request, file, startTime);
    request.onerror = () => fail("The connection was interrupted.");
    request.onabort = () => fail("Upload cancelled.");
    request.send(file);
  }

  // Measures the upload speed, smoothed so the time left does not jump around.
  // Returns a function: give it the bytes sent so far, it gives back the speed in bytes per second.
  function makeSpeedMeter(startTime: number) {
    let speed = 0;
    let lastLoaded = 0;
    let lastTime = startTime;
    return (loaded: number) => {
      const now = performance.now();
      const secondsSinceLastSample = (now - lastTime) / 1000;
      if (secondsSinceLastSample >= SECONDS_BETWEEN_SPEED_SAMPLES) {
        const currentSpeed = (loaded - lastLoaded) / secondsSinceLastSample;
        speed = speed
          ? speed * SPEED_SMOOTHING + currentSpeed * (1 - SPEED_SMOOTHING)
          : currentSpeed;
        lastLoaded = loaded;
        lastTime = now;
      }
      return speed;
    };
  }

  // The upload is complete: go on to the job page, or show what went wrong.
  function whenServerAnswers(
    request: XMLHttpRequest,
    file: File,
    startTime: number,
  ) {
    const averageSpeed = file.size / ((performance.now() - startTime) / 1000);
    speedText.textContent = "average " + Format.bytes(averageSpeed) + "/s";
    if (request.status === 200) {
      location.href = JSON.parse(request.responseText).url;
    } else {
      fail(
        errorMessage(request.responseText) ||
          `Upload failed (${request.status})`,
      );
    }
  }

  function showProgress(loaded: number, total: number, speed: number) {
    const percent = (loaded / total) * 100;
    bar.style.setProperty("--p", String(loaded / total)); // how full the bar is (0 to 1)
    bytesText.textContent = `${Format.bytes(loaded)} of ${Format.bytes(total)} (${percent.toFixed(0)}%)`;
    speedText.textContent = speed ? Format.bytes(speed) + "/s" : "";
    timeLeftText.textContent =
      speed && loaded < total
        ? Format.duration((total - loaded) / speed) + " left"
        : "Processing";
  }

  // The server answers errors as JSON ({"detail": "..."}) or, rarely, as plain text.
  function errorMessage(responseText: string): string {
    try {
      return JSON.parse(responseText).detail;
    } catch {
      return responseText;
    }
  }

  // Stop, show the message, and let the user pick a file again.
  function fail(message: string) {
    uploadRequest = null;
    progressBox.hidden = true;
    zone.hidden = false;
    input.value = "";
    errorBox.textContent = message;
    errorBox.hidden = false;
  }
})();
