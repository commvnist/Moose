// What the page shares with its worker, made once: the client and
// the profiles it reads.

import { Client } from "./client";
import { Profiles } from "./profileStore";

export const client = new Client();
export const profiles = new Profiles(client);
