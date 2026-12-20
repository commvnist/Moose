// What the page shares with its worker, made once: the client, the
// calls it makes and the profiles it reads.

import { Calls } from "./call";
import { Client } from "./client";
import { Profiles } from "./profiles";

export const client = new Client();
export const calls = new Calls(client);
export const profiles = new Profiles(client);
