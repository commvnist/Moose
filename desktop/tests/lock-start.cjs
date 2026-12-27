// Loaded into the app before its own code (window.spec.ts): what it says goes
// to the file MOOSE_TEST_SAID, and MOOSE_TEST_ANSWER is the person's answer.
const { appendFileSync } = require("node:fs");
const { app, dialog } = require("electron");
const { MOOSE_TEST_SAID: said = "", MOOSE_TEST_ANSWER: answer = "0" } = process.env;
dialog.showErrorBox = (title, text) => appendFileSync(said, `${title}\n${text}\n`);
dialog.showMessageBox = /** @type {any} */ (async (/** @type {{ message: string, detail: string }} */ { message, detail }) => (appendFileSync(said, `${message}\n${detail}\n`), { response: Number(answer) }));
app.relaunch = () => appendFileSync(said, "opens again\n");
