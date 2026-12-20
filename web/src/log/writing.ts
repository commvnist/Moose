// Whom a conversation's messages may mention, for every field in it that a
// message is written in.

import { createContext, useContext } from "react";
import type { MentionOption } from "../mentions";

export const MentionOptions = createContext<MentionOption[]>([]);
export const useMentionOptions = () => useContext(MentionOptions);
