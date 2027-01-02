// What the page asks of the worker about a library (worker/publishing.ts).
// `community`: the host of the community meant, else the one shown.

import type { ItemKind } from "../library";

export type LibraryRequest = { community?: string; channel: number } & (
  /// Makes an item; answers its root's message id once the server has it.
  | { op: "createItem"; kind: ItemKind; name: string; about: string }
  /// Publishes a version of item `item` (its root's id) with `files`, as they
  /// are; answers once it is published. `number`: a document's, 0 for a
  /// release. `madeFrom`: the `ref` of the version it was made from. `goOn`:
  /// the set of a publication that broke off, with the files that aren't up.
  | { op: "publishVersion"; item: number; name: string; number: number; notes: string; preRelease: boolean; madeFrom: string | null; files: File[]; goOn?: string }
  /// Adds files to the version `version` (its message id).
  | { op: "addFiles"; item: number; version: number; files: File[]; goOn?: string }
  /// Gives item `item` (its root's id) another name and description; by its
  /// maker alone, as with any message.
  | { op: "editItem"; item: number; name: string; about: string }
  /// Says anew all an edit may change of a version.
  | { op: "editVersion"; item: number; version: number; name: string; notes: string; preRelease: boolean; withdrawn: string | null }
  | { op: "deleteVersion"; item: number; version: number }
  /// Reads the library's items: the first (`before` 0), or older ones.
  | { op: "loadItems"; before: number }
  /// Answers the publications begun and not finished (`Unfinished[]`).
  | { op: "unfinished" }
  | { op: "dropUnfinished"; set: string }
  /// Answers a version's files (`LibraryFile[]`), reading its list first where
  /// it has one of its own.
  | { op: "versionFiles"; version: number }
);
