import { useState } from "react";
import ControlPlane from "./ControlPlane";
import RunConsole from "./RunConsole";

export default function App() {
  const [tab, setTab] = useState<"run" | "board">("run");
  return (
    <main className="deck">
      <h1>Crosstrees</h1>
      <nav className="tabs" role="tablist" aria-label="Views">
        <button
          role="tab"
          aria-selected={tab === "run"}
          onClick={() => setTab("run")}
        >
          Run
        </button>
        <button
          role="tab"
          aria-selected={tab === "board"}
          onClick={() => setTab("board")}
        >
          Control plane
        </button>
      </nav>
      {tab === "run" ? <RunConsole /> : <ControlPlane />}
    </main>
  );
}