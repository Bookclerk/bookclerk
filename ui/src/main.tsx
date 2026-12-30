/** Operator SPA entry — mounts the root App into `#root`. */
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import { ThemeProvider } from "@/components/ThemeProvider";
import { captureArrival } from "@/lib/arrival";
import { markWindowRequests } from "@/lib/windowRequests";
import "./index.css";

// Before anything reads the address.
captureArrival();
markWindowRequests();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <ThemeProvider>
      <App />
    </ThemeProvider>
  </StrictMode>,
);
