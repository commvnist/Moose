// A call goes to the person's own server, whose address the app is told. The
// public servers LiveKit names beside it (Google's and Twilio's, unless its
// settings say otherwise) would only tell this device its own address, and
// learn it, and when somebody calls.

/// `config` without the servers that only tell a device its address; a relay
/// (`turn:`) stays.
export function withoutStun<C extends RTCConfiguration | undefined>(config: C): C {
  if (!config?.iceServers) return config;
  const iceServers = config.iceServers
    .map((server) => ({ ...server, urls: [server.urls].flat().filter((url) => !/^stuns?:/i.test(url)) }))
    .filter((server) => server.urls.length > 0);
  return { ...config, iceServers };
}

/// Has every connection this page makes from now on ask no such server.
export function askNoOthers() {
  const Original = globalThis.RTCPeerConnection;
  globalThis.RTCPeerConnection = class extends Original {
    constructor(config?: RTCConfiguration) {
      super(withoutStun(config));
    }

    override setConfiguration(config?: RTCConfiguration) {
      super.setConfiguration(withoutStun(config));
    }
  };
}
