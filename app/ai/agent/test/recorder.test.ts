// The live test's proxy must let go of its tunnels, or the real run never ends (it didn't, once).
import { describe, expect, it } from "vitest";
import { connect, createServer, type AddressInfo, type Socket } from "node:net";
import { API_HOST, recorder } from "./recorder.ts";

const closed = (socket: Socket) => new Promise<string>((done) => socket.once("close", () => done("closed")));
const within = (ms: number, what: Promise<string>) => Promise.race([what, new Promise<string>((done) => setTimeout(() => done("still open"), ms))]);

describe("the live test's proxy", () => {
  it("closes both ends of an open tunnel", async () => {
    let served: Socket | undefined;
    // Stands in for the API: it keeps the connection, as a keep-alive server does, even when the other end is done.
    const api = createServer({ allowHalfOpen: true }, (s) => (served = s));
    await new Promise<void>((done) => api.listen(0, "127.0.0.1", done));
    const proxy = await recorder(true, { host: "127.0.0.1", port: (api.address() as AddressInfo).port });
    const client = connect(Number(new URL(proxy.url).port), "127.0.0.1");
    client.on("error", () => {});
    const answer = new Promise<string>((done) => client.once("data", (d) => done(String(d))));
    client.write(`CONNECT ${API_HOST} HTTP/1.1\r\nHost: ${API_HOST}\r\n\r\n`);
    expect(await answer).toContain("200");
    await expect.poll(() => served).toBeDefined();
    served!.on("error", () => {});
    served!.resume();
    const clientGone = closed(client);
    try {
      proxy.close();
      // The API's end hears the proxy hang up.
      const hungUp = new Promise<string>((done) => served!.once("end", () => done("hung up")));
      expect(await within(2000, clientGone)).toBe("closed");
      expect(await within(2000, hungUp)).toBe("hung up");
      expect(proxy.asked).toEqual([`CONNECT ${API_HOST}`]);
    } finally {
      client.destroy();
      served?.destroy();
      api.close();
    }
  });
});
