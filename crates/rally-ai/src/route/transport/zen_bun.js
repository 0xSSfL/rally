// Rally-owned, one-request HTTP helper. Request data arrives only on stdin.
// stdout is a bounded binary protocol: u32-be length, tag, payload.
import { once } from "node:events";

const MAX_INPUT = 96 * 1024 * 1024;
async function frame(tag, payload = Buffer.alloc(0)) {
  const size = Buffer.alloc(4);
  size.writeUInt32BE(payload.length + 1);
  for (const bytes of [size, Buffer.from(tag), payload]) {
    if (!process.stdout.write(bytes)) await once(process.stdout, "drain");
  }
}

try {
  if (typeof Bun === "undefined") throw new Error("runtime");
  let length = 0;
  const parts = [];
  for await (const part of process.stdin) {
    length += part.length;
    if (length > MAX_INPUT) throw new Error("input");
    parts.push(part);
  }
  const input = JSON.parse(Buffer.concat(parts).toString("utf8"));
  const response = await fetch(input.url, {
    method: input.method,
    headers: input.headers,
    body: input.body === null ? undefined : Buffer.from(input.body, "base64"),
    proxy: input.proxy ?? undefined,
    // Do not forward credentials or leave the selected host through a redirect.
    redirect: "manual",
  });
  const headers = Buffer.from(JSON.stringify({
    status: response.status,
    headers: Object.fromEntries(response.headers),
  }));
  if (headers.length > 1024 * 1024) throw new Error("headers");
  await frame("H", headers);
  if (response.body) {
    for await (const chunk of response.body) {
      const bytes = Buffer.from(chunk);
      for (let at = 0; at < bytes.length; at += 65536) {
        await frame("D", bytes.subarray(at, at + 65536));
      }
    }
  }
  await frame("E");
} catch {
  // Never print fetch exceptions: they can contain URLs, auth, or request data.
  await frame("X");
  process.exitCode = 1;
}
