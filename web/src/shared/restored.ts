// What a server lost that was put back to an older backup.

import type { View } from "./protocol";

/// Whether the server of `view` lost message `id`.
export const serverLost = (view: Pick<View, "numbersLost"> | null | undefined, id: number): boolean => !!view?.numbersLost?.some(([after, through]) => after < id && id <= through);
