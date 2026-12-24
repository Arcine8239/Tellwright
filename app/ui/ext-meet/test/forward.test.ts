import { describe, expect, it } from "vitest";
import { forwarder } from "../src/forward";
import { pairingFrom, send as post, type SendResult } from "../src/post";
import type { Pairing, ReaderEvent } from "../src/events";

const ev = (n: number): ReaderEvent => ({ t_ms: n, platform: "meet", kind: { type: "Speaking", name: `P${n}` } });

describe("forwarder (the service worker's posting)", () => {
  it("adds the browser tab, so the core can tell one call's tab from another", async () => {
    const sent: ReaderEvent[] = [];
    const forward = forwarder(async () => ({ port: 1, token: "t" }), async (e) => (sent.push(e), "ok"), () => {});
    await forward(ev(1), 42);
    expect(sent).toEqual([{ ...ev(1), tab: 42 }]);
  });

  it("VB-08: posts one at a time, in the order the page saw them", async () => {
    const order: number[] = [];
    let release!: () => void;
    const first = new Promise<void>((r) => (release = r));
    const send = async (e: ReaderEvent): Promise<SendResult> => {
      if (e.t_ms === 1) await first;
      order.push(e.t_ms);
      return "ok";
    };
    const forward = forwarder(async () => ({ port: 1, token: "t" }), send, () => {});
    const a = forward(ev(1), 1);
    const b = forward(ev(2), 1);
    release();
    await Promise.all([a, b]);
    expect(order).toEqual([1, 2]);
  });

  it("shows each result on the toolbar icon, and keeps going after a failure", async () => {
    const shown: SendResult[] = [];
    const results: SendResult[] = ["unreachable", "ok"];
    const forward = forwarder(async () => ({ port: 1, token: "t" }), async () => results.shift()!, (r) => shown.push(r));
    await forward(ev(1), 1);
    await forward(ev(2), 1);
    expect(shown).toEqual(["unreachable", "ok"]);
  });

  it("vb-n2: a post the listener never answers times out, and the next queued post then goes", async () => {
    const urls: string[] = [];
    let calls = 0;
    const fetchFn = (url: string, init: RequestInit) => {
      calls++;
      urls.push(url);
      if (calls === 1)
        return new Promise<Response>((_, reject) =>
          init.signal?.addEventListener("abort", () => reject(new DOMException("timed out", "TimeoutError"))),
        );
      return Promise.resolve(new Response(null, { status: 204 }));
    };
    const shown: SendResult[] = [];
    const forward = forwarder(async () => ({ port: 1, token: "t" }), (e, p) => post(e, p, fetchFn, 20), (r) => shown.push(r));
    const first = forward(ev(1), 1);
    const second = forward(ev(2), 1);
    expect(await Promise.all([first, second])).toEqual(["unreachable", "ok"]);
    expect(shown).toEqual(["unreachable", "ok"]);
    expect(calls).toBe(2);
  });

  it("VB-13: with empty storage nothing is posted", async () => {
    const sent: ReaderEvent[] = [];
    const getPairing = async (): Promise<Pairing | null> => pairingFrom({});
    const send = async (e: ReaderEvent, p: Pairing | null): Promise<SendResult> => {
      if (!p) return "unpaired";
      sent.push(e);
      return "ok";
    };
    const shown: SendResult[] = [];
    await forwarder(getPairing, send, (r) => shown.push(r))(ev(1), 1);
    expect(sent).toEqual([]);
    expect(shown).toEqual(["unpaired"]);
  });
});
