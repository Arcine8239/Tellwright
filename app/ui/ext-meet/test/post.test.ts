import { describe, expect, it } from "vitest";
import { pairingFrom, post, send } from "../src/post";
import type { ReaderEvent } from "../src/events";

const event: ReaderEvent = {
  t_ms: 1_700_000_000_000,
  platform: "meet",
  kind: { type: "Speaking", name: "Priya" },
};

function recordingFetch(status = 204) {
  const calls: { url: string; init: RequestInit }[] = [];
  const fetchFn = async (url: string, init: RequestInit) => {
    calls.push({ url, init });
    return new Response(null, { status });
  };
  return { calls, fetchFn };
}

describe("post", () => {
  it("post_carries_token: sends the event to the local listener with X-Whisper-Token", async () => {
    const { calls, fetchFn } = recordingFetch();
    const sent = await post(event, { port: 47821, token: "tok-123" }, fetchFn);

    expect(sent).toBe(true);
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("http://127.0.0.1:47821/events");
    expect(calls[0].init.method).toBe("POST");
    const headers = new Headers(calls[0].init.headers);
    expect(headers.get("X-Whisper-Token")).toBe("tok-123");
    expect(headers.get("Content-Type")).toBe("application/json");
    expect(JSON.parse(String(calls[0].init.body))).toEqual(event);
  });

  it("no_posts_without_pairing: nothing is sent with no port or no token", async () => {
    const { calls, fetchFn } = recordingFetch();
    expect(await post(event, null, fetchFn)).toBe(false);
    expect(calls).toHaveLength(0);
  });

  it("reports a refused event (401) as not sent", async () => {
    const { fetchFn } = recordingFetch(401);
    expect(await post(event, { port: 47821, token: "wrong" }, fetchFn)).toBe(false);
  });

  it("reports a listener that is not running as not sent, without throwing", async () => {
    const fetchFn = async () => {
      throw new TypeError("Failed to fetch");
    };
    expect(await post(event, { port: 47821, token: "tok" }, fetchFn)).toBe(false);
  });
});

describe("pairingFrom", () => {
  it("accepts a valid port and token, trimming the pasted token", () => {
    expect(pairingFrom({ port: 47821, token: "  tok-123\n" })).toEqual({ port: 47821, token: "tok-123" });
    expect(pairingFrom({ port: "47821", token: "tok" })).toEqual({ port: 47821, token: "tok" });
  });

  it.each([
    [{}],
    [{ port: 47821 }],
    [{ token: "tok" }],
    [{ port: 47821, token: "   " }],
    [{ port: 0, token: "tok" }],
    [{ port: 65536, token: "tok" }],
    [{ port: 478.5, token: "tok" }],
    [{ port: "abc", token: "tok" }],
    [null],
    [undefined],
  ])("rejects missing or bad pairing %j", (raw) => {
    expect(pairingFrom(raw)).toBeNull();
  });
});

describe("send (the result the options page and the toolbar badge show)", () => {
  it.each([
    [204, "ok"],
    [200, "ok"],
    [401, "refused"],
    [403, "refused"],
    [500, "unreachable"],
  ] as const)("HTTP %i -> %s", async (status, result) => {
    const { fetchFn } = recordingFetch(status);
    expect(await send(event, { port: 47821, token: "tok" }, fetchFn)).toBe(result);
  });

  it("is unreachable when nothing listens on the port", async () => {
    const fetchFn = async () => {
      throw new TypeError("Failed to fetch");
    };
    expect(await send(event, { port: 47821, token: "tok" }, fetchFn)).toBe("unreachable");
  });

  it("vb-n2: gives up on a listener that never answers, so the posts behind it still go", async () => {
    let signal: AbortSignal | null | undefined;
    const hung = (_url: string, init: RequestInit) =>
      new Promise<Response>((_, reject) => {
        signal = init.signal;
        init.signal?.addEventListener("abort", () => reject(new DOMException("timed out", "TimeoutError")));
      });
    expect(await send(event, { port: 47821, token: "tok" }, hung, 20)).toBe("unreachable");
    expect(signal?.aborted).toBe(true);
  });

  it("is unpaired, and fetches nothing, without a pairing", async () => {
    const { calls, fetchFn } = recordingFetch();
    expect(await send(event, null, fetchFn)).toBe("unpaired");
    expect(calls).toHaveLength(0);
  });
});
