// The page of one job. The server renders its parts; this fetches them again whenever the job changes.
import { message, send } from "./api";
import { morphInside } from "./morph";
import { animate } from "./navigate";

interface News {
  revision: number;
  state: string;
  title: string;
  parts: Record<string, string>;
  log: { t: number; level: string; message: string }[];
  log_total: number;
  finished: boolean;
}

const wait = (milliseconds: number) => new Promise((resolve) => setTimeout(resolve, milliseconds));

/** Follow the job of the open page until it is finished or the page is left. */
export async function followJob(ready: (part: ParentNode) => void) {
  const job = document.getElementById("job");
  if (!job) return;
  const leave = new AbortController();
  document.addEventListener("page-leave", () => leave.abort(), {
    once: true,
  });
  const lines = document.getElementById("log")!;
  const shown = new Map<string, string>();
  let state = job.dataset.state;
  let revision = 0; // the first answer comes at once and brings the log
  let log = 0;
  let failures = 0;
  while (!leave.signal.aborted) {
    try {
      const url = `/partials/jobs/${job.dataset.id}?revision=${revision}&log=${log}`;
      const news = await send<News>("GET", url, undefined, leave.signal);
      failures = 0;
      const changed = news.state !== state;
      const update = () => {
        for (const [id, html] of Object.entries(news.parts)) {
          // While the settings are being filled in, they are the user's.
          const filling = id === "job-main" && state === "review" && news.state === "review";
          const first = revision === 0 && news.revision === Number(job.dataset.revision);
          const same = shown.get(id) === html || first || filling;
          shown.set(id, html);
          if (same) continue;
          const part = document.getElementById(id)!;
          if (changed) {
            part.innerHTML = html;
            part.animate({ opacity: [0, 1] }, 250);
          } else morphInside(part, html);
          ready(part);
        }
      };
      if (changed) {
        job.dataset.state = news.state;
        job.classList.toggle("just-signed", news.state === "done");
        await animate(update);
      } else update();
      append(lines, news.log);
      if (changed) {
        state = news.state;
        document.title = `${news.title} · Sideload Signer`;
        document.dispatchEvent(new Event("jobs-changed"));
        if (news.state === "done" || news.state === "review") scrollTo({ top: 0, behavior: "instant" });
      } else if (state === "running") document.title = `${news.title} · Sideload Signer`;
      ({ revision } = news);
      log = news.log_total;
      if (news.finished) return;
    } catch (error) {
      if (leave.signal.aborted) return;
      if (message(error).includes("404")) return;
      await wait(Math.min(1000 * 2 ** failures++, 15000));
    }
  }
}

function append(box: HTMLElement, entries: News["log"]) {
  const atEnd = box.scrollHeight - box.scrollTop - box.clientHeight < 40;
  for (const { t, level, message } of entries) {
    const line = document.createElement("p");
    line.className = level;
    const time = document.createElement("time");
    time.textContent = new Date(t * 1000).toLocaleTimeString("en-GB");
    line.append(time, message);
    box.append(line);
  }
  if (atEnd && entries.length) box.scrollTop = box.scrollHeight;
}
