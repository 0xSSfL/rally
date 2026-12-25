import { afterEach, describe, expect, it, vi } from "vitest";

import { listAllMessages } from "./api";

function page(ids: string[], next: string | null) {
  return {
    ok: true,
    status: 200,
    statusText: "OK",
    text: async () =>
      JSON.stringify({
        data: ids.map((id) => ({ id, type: "user" })),
        cursor: { previous: null, next },
      }),
  };
}

afterEach(() => vi.unstubAllGlobals());

describe("listAllMessages", () => {
  it("pages through the cursor so export is not capped at 200", async () => {
    const first = Array.from({ length: 200 }, (_, i) => `msg_${i}`);
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(page(first, "cursor-2"))
      .mockResolvedValueOnce(page(["msg_200", "msg_201"], "cursor-3"));
    vi.stubGlobal("fetch", fetchMock);

    const all = await listAllMessages("ses_1");
    expect(all).toHaveLength(202);
    expect(all[0].id).toBe("msg_0");
    expect(all[201].id).toBe("msg_201");
    expect(String(fetchMock.mock.calls[0][0])).toContain("order=asc&limit=200");
    expect(String(fetchMock.mock.calls[1][0])).toContain("cursor=cursor-2");
    // Short second page stops paging even though a cursor was offered.
    expect(fetchMock).toHaveBeenCalledTimes(2);
  });

  it("stops on a repeated cursor instead of looping", async () => {
    const full = Array.from({ length: 200 }, (_, i) => `msg_${i}`);
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(page(full, "same"))
      .mockResolvedValueOnce(page(full, "same"));
    vi.stubGlobal("fetch", fetchMock);

    const all = await listAllMessages("ses_1");
    expect(all).toHaveLength(200);
    expect(fetchMock).toHaveBeenCalledTimes(2);
  });
});
