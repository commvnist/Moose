// Calls where only the web's port is open: which addresses the browser is
// offered then (callWeb.ts). That a call goes through so, with the real call
// server and `moosed front`, is in onboarding.spec.ts.

import { test, expect } from "@playwright/test";
import { atPort, webPort } from "../src/callWeb";

const SDP = [
  "v=0", "s=-", "a=ice-ufrag:sess", "a=ice-pwd:x",
  "m=audio 9 UDP/TLS/RTP/SAVPF 111", "a=mid:0", "a=ice-ufrag:Abc1",
  "a=candidate:12 1 udp 2130706431 203.0.113.7 7882 typ host",
  "a=candidate:34 1 tcp 1671430143 203.0.113.7 7881 typ host tcptype passive",
  "a=candidate:34 2 tcp 1671430143 203.0.113.7 7881 typ host tcptype passive",
  "m=application 9 UDP/DTLS/SCTP webrtc-datachannel", "a=mid:1",
  "a=candidate:56 1 tcp 1671430143 2001:db8::7 7881 typ host tcptype passive ufrag sess",
  "a=candidate:78 1 tcp 1671430143 203.0.113.7 443 typ host tcptype passive", "",
].join("\r\n");

test("the call server's TCP address is offered again at the web's port, after every other way", () => {
  expect(atPort(SDP, 443)).toEqual([
    { candidate: "candidate:34443 1 tcp 1 203.0.113.7 443 typ host tcptype passive", sdpMid: "0", usernameFragment: "Abc1" },
    { candidate: "candidate:56443 1 tcp 1 2001:db8::7 443 typ host tcptype passive ufrag sess", sdpMid: "1", usernameFragment: "sess" },
  ]);
  expect(atPort("", 443)).toEqual([]);
});

test("the web's port is the one the call server was reached at", () => {
  expect(webPort("wss://chat.example/livekit")).toBe(443);
  expect(webPort("wss://chat.example:8443/door/livekit")).toBe(8443);
  expect(webPort("ws://127.0.0.1:7880")).toBeNull();
});
