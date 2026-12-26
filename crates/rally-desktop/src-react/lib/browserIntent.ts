/** Explicit user request to see/use the Rally browser (not websearch). */
export function isExplicitBrowserRequest(text: string): boolean {
  const value = text.toLowerCase();
  if (/\b(don't|do not|never|no need to|without)\b[^.]{0,40}\b(browser|chrome|chromium|firefox|brave)\b/.test(value)) return false;
  if (/\b(open|read|show)\b[^.]{0,30}\bfile\b[^.]{0,40}\b(browser|chrome)\b/.test(value)) return false;
  if (/\b(about|how|explain|what is)\b[^.]{0,40}\b(browser|chrome)\b/.test(value) && !/\b(open|launch|use|search|browse)\b[^.]{0,30}\b(browser|chrome)\b/.test(value)) return false;
  return (
    /\b(open|use|launch|start|show|go to|visit)\b[^.]{0,50}\b(browser|chrome|chromium|firefox|brave)\b/.test(value) ||
    /\b(search|look up|check|browse)\b[^.]{0,80}\b(in|on|using|with)\s+(the\s+|your\s+|rally\s+)?(browser|chrome|chromium|firefox|brave)\b/.test(value) ||
    /\b(browser|chrome)\s+search\b/.test(value)
  );
}

export const BROWSER_REQUESTED_EVENT = "rally:browser-requested";
