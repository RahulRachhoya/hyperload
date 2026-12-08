// Where people get HyperLoad and its extension. Fill in each store URL once the listing is live;
// an empty URL hides that button. Keep in sync with extension/popup.js and browser.rs.
export const REPO = "https://github.com/RahulRachhoya/hyperload";
export const RELEASES = `${REPO}/releases/latest`;

export const STORES: { browser: string; url: string; note: string }[] = [
  { browser: "Chrome Web Store", url: "", note: "Chrome, Brave, Vivaldi, Opera" },
  { browser: "Edge Add-ons", url: "", note: "Microsoft Edge" },
  { browser: "Firefox Add-ons", url: "", note: "Firefox" },
];
