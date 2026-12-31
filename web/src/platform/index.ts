// Chooses the Platform implementation once, from the bridges the shell added
// before the page loaded: Android's key bridge, Electron's preload bridge, an
// Android package without one, or the plain browser.

import type { DesktopBridge } from "../desktop";
import { android, type MooseKeys } from "./android";
import { browser } from "./browser";
import { electron } from "./electron";
import type { Platform } from "./types";

export type { Platform } from "./types";

const packaged = import.meta.env.VITE_MOOSE_PACKAGED === "1";
const desktop = (globalThis as { mooseDesktop?: DesktopBridge }).mooseDesktop;
const phone = (globalThis as { mooseKeys?: MooseKeys }).mooseKeys;

export const platform: Platform = phone || (packaged && !desktop) ? android(phone) : desktop ? electron(desktop) : browser();
