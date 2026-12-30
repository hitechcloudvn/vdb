import "@fontsource/sarabun/vietnamese-400.css"; import "@fontsource/sarabun/latin-400.css";
import "@fontsource/sarabun/vietnamese-600.css"; import "@fontsource/sarabun/latin-600.css";
import "@fontsource/sarabun/vietnamese-700.css"; import "@fontsource/sarabun/latin-700.css";
import "./style.css";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { lazy, StrictMode, Suspense } from "react";
import { createRoot } from "react-dom/client";
import { BrowserRouter, HashRouter } from "react-router-dom";
import { ApiError, isNative } from "./api";
import { Gate } from "./login";

const App = __APP__ === "admin" ? lazy(() => import("./admin")) : lazy(() => import("./portal"));
const Router = isNative ? HashRouter : BrowserRouter;
const qc = new QueryClient({ defaultOptions: { queries: {
  // Vẫn gửi khi trình duyệt báo mất mạng, để lỗi hiện ra thay vì chờ mãi.
  networkMode: "always", staleTime: 5000, retry: (n, e) => n < 2 && !(e instanceof ApiError && e.status >= 400 && e.status < 500),
} } });

createRoot(document.getElementById("root")!).render(<StrictMode><QueryClientProvider client={qc}>
  <Router basename={isNative ? undefined : import.meta.env.BASE_URL.replace(/\/$/, "")}>
    <Gate>{(me) => <Suspense fallback={null}><App me={me} /></Suspense>}</Gate>
  </Router></QueryClientProvider></StrictMode>);
