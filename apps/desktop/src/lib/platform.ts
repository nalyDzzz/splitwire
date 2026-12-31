// What differs between Windows and Linux in the UI. The browser preview shows
// the system it runs on; `?platform=windows` or `?platform=linux` picks one.

const forced = new URLSearchParams(globalThis.location?.search ?? "").get("platform");

export const isLinux = forced ? forced === "linux" : /Linux/.test(globalThis.navigator?.userAgent ?? "");

/** Said where something needs admin rights. */
export const ASKS_PERMISSION = isLinux ? "You'll be asked for your password once." : "Windows asks for permission once.";
