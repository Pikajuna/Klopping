import React from "react";
import ReactDOM from "react-dom/client";
import "@fontsource-variable/archivo/wdth.css";
import "./styles/tokens.css";
import "./styles/animations.css";
import "./styles/app.css";
import App from "./App";
import { invoke } from "@tauri-apps/api/core";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);

// The window starts hidden; reveal it once the first frame is painted so it never flashes blank.
requestAnimationFrame(() => {
  requestAnimationFrame(() => {
    void invoke("app_ready").catch(() => {});
  });
});
