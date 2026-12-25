import { RouterProvider } from "@tanstack/react-router";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { installErrorLogging, log } from "./lib/log";
import { router } from "./router";
import "./index.css";

installErrorLogging();

const container = document.getElementById("app");
if (!container) throw new Error('rally: missing root element "#app"');

log("info", "webview", `frontend started at ${window.location.href}`);

createRoot(container).render(
  <StrictMode>
    <RouterProvider router={router} />
  </StrictMode>,
);
