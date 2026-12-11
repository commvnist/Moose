// Stands between the first test server and LiveKit's room service, so a
// test can play a hostile server that never takes anyone out of a call:
// while POST /hostile is on, RemoveParticipant and UpdateParticipant are
// answered as done without reaching LiveKit. Everything else passes on.
// E2E_LIVEKIT_PORT names LiveKit, E2E_LIVEKIT_API_PORT this stand-in.
import http from "node:http";

const target = Number(process.env.E2E_LIVEKIT_PORT ?? 7880);
const port = Number(process.env.E2E_LIVEKIT_API_PORT ?? target + 3);
let hostile = false;

http
  .createServer((request, response) => {
    if (request.url === "/hostile") {
      let body = "";
      request.on("data", (chunk) => (body += chunk));
      request.on("end", () => {
        hostile = body === "on";
        response.end(hostile ? "on" : "off");
      });
      return;
    }
    if (request.url === "/healthz") return response.end("ok");
    if (
      hostile &&
      /\/(RemoveParticipant|UpdateParticipant)$/.test(request.url ?? "")
    ) {
      request.resume();
      response.writeHead(200, { "content-type": "application/json" });
      return response.end("{}");
    }
    const upstream = http.request(
      {
        host: "127.0.0.1",
        port: target,
        path: request.url,
        method: request.method,
        headers: request.headers,
      },
      (reply) => {
        response.writeHead(reply.statusCode ?? 502, reply.headers);
        reply.pipe(response);
      },
    );
    upstream.on("error", (error) => {
      response.writeHead(502);
      response.end(String(error));
    });
    request.pipe(upstream);
  })
  .listen(port, "127.0.0.1");
