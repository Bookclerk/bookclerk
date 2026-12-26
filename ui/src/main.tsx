/** Operator SPA entry — mounts the root App into `#root`. */
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import { ThemeProvider } from "@/components/ThemeProvider";
import { refreshLibraryTheme } from "@/lib/libraryTheme";
import { markWindowRequests } from "@/lib/windowRequests";
import "./index.css";

markWindowRequests();
void refreshLibraryTheme();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <ThemeProvider>
      <App />
    </ThemeProvider>
  </StrictMode>,
);
