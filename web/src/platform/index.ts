// Chooses the Platform implementation once, from the bridges the shell added
// before the page loaded: Android's bridges, Electron's preload bridge, an
// Android package without one, or the plain browser. The app-vs-browser flags
// keep their existing meaning, independent of which bridge a test stands in.

import type { AppServers } from "../appServers";
import type { DesktopBridge } from "../desktop";
import { android, type MooseKeys } from "./android";
import { browser } from "./browser";
import { electron } from "./electron";
import type { Platform, PlatformEnvironment } from "./types";

export type { Platform } from "./types";

const shell = globalThis as {
  mooseDesktop?: DesktopBridge;
  mooseKeys?: MooseKeys;
  mooseServers?: AppServers;
  mooseFinger?: unknown;
  moosePasskey?: unknown;
  mooseMove?: unknown;
  mooseMoving?: unknown;
  moosePush?: unknown;
  mooseTheme?: unknown;
  mooseUpdates?: unknown;
};

const packaged = import.meta.env?.VITE_MOOSE_PACKAGED === "1";
const desktop = shell.mooseDesktop;
const phone = shell.mooseKeys;
const env: PlatformEnvironment = {
  packaged,
  inApp: packaged || !!desktop || !!phone,
  inPhoneApp: !!phone || (packaged && !desktop),
  servers: shell.mooseServers ?? desktop?.servers,
};
const androidShell = !!(
  phone ||
  shell.mooseFinger ||
  shell.moosePasskey ||
  shell.mooseMove ||
  shell.mooseMoving ||
  shell.moosePush ||
  shell.mooseServers ||
  shell.mooseTheme ||
  shell.mooseUpdates
);

export const platform: Platform = desktop
  ? electron(desktop, env)
  : androidShell || packaged
    ? android(phone, env)
    : browser(env);
