// The live test's proxy (test/live-program.ts), in its own file so its tests need no real API.
import { createServer } from "node:http";
import { connect, type AddressInfo, type Socket } from "node:net";

export const API_HOST = "api.anthropic.com:443";

// Records every address asked for. Lets nothing through, except the API itself in the real run.
export async function recorder(real: boolean, api = { host: "api.anthropic.com", port: 443 }) {
  const asked: string[] = [];
  // A tunnel's two sockets are no longer the server's once CONNECT is taken, so they are kept here.
  const open = new Set<Socket>();
  const hold = (socket: Socket) => {
    open.add(socket);
    socket.once("close", () => open.delete(socket));
  };
  const server = createServer((req, res) => {
    asked.push(`${req.method} ${new URL(req.url ?? "/", "http://unknown").host}`);
    res.writeHead(403).end();
  });
  server.on("connect", (req, socket, head) => {
    const target = req.url ?? "";
    asked.push(`CONNECT ${target}`);
    socket.on("error", () => {});
    hold(socket as Socket);
    if (!real || target !== API_HOST) return void socket.end("HTTP/1.1 403 Forbidden\r\n\r\n");
    const up = connect(api.port, api.host, () => {
      socket.write("HTTP/1.1 200 Connection Established\r\n\r\n");
      up.write(head);
      up.pipe(socket);
      socket.pipe(up);
    });
    hold(up);
    up.on("error", () => socket.destroy());
  });
  const close = () => {
    for (const socket of open) socket.destroy();
    server.closeAllConnections();
    server.close();
  };
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  return { url: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, asked, close };
}
