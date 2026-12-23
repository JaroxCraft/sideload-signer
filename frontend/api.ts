// Talking to the server.

/** Other sites cannot send this header, so the server knows a change comes from our own page. */
export const OWN_PAGE = { "X-Requested-With": "sideload-signer" };

export function message(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

/** Files (FormData) go as they are, everything else as JSON. */
export async function send<T = unknown>(
  method: string,
  url: string,
  body?: unknown,
  signal?: AbortSignal,
): Promise<T> {
  const files = body instanceof FormData;
  const headers: Record<string, string> = { ...OWN_PAGE };
  if (body !== undefined && !files)
    headers["Content-Type"] = "application/json";
  const response = await fetch(url, {
    method,
    headers,
    signal,
    body: files ? body : JSON.stringify(body),
  });
  if (response.status === 401) {
    location.href = "/login?next=" + encodeURIComponent(location.pathname);
    throw new Error("Not logged in");
  }
  const json = response.headers.get("content-type")?.includes("json");
  const data = json ? await response.json() : await response.text();
  if (!response.ok)
    throw new Error(
      (json && data.detail) || `The server said: ${response.status}`,
    );
  return data;
}

export const post = <T>(url: string, body?: unknown) =>
  send<T>("POST", url, body);
