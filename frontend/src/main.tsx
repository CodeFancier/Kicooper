import { createRoot } from "react-dom/client";
import "./styles.css";
import { ProxyPanel } from "./proxy/ProxyPanel";

createRoot(document.getElementById("root")!).render(<ProxyPanel />);
