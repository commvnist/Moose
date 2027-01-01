import { P } from "../../src/shared/permissions";

/// A permission set as the view has it.
export const permissionsOf = (...names: (keyof typeof P)[]): number => Number(names.reduce((all, name) => all | P[name], 0n));
