// The provider configuration fields, shared by the coordinator-model page
// and the welcome chat: a local model file (name + path display) or cloud
// provider fields. Save behavior lives with each page.
import type { ProviderKind } from "../api";
import { modelNameFromPath } from "../modelName";
import LocalModelPicker from "./LocalModelPicker";

export interface ProviderFieldsValue {
  provider: ProviderKind;
  baseUrl: string;
  apiKey: string;
  /** Model name/identifier (a local model's name is its file's stem). */
  model: string;
  /** Local model file path ("" when none is selected). */
  modelPath: string;
}

export default function ModelProviderFields({
  mode,
  value,
  onChange,
}: {
  mode: "local" | "cloud";
  value: ProviderFieldsValue;
  onChange: (patch: Partial<ProviderFieldsValue>) => void;
}) {
  if (mode === "local") {
    return (
      <>
        <p className="view-note" style={{ fontSize: "0.85rem", margin: "0 0 0.8rem" }}>
          Select a model file from your disk — crosstrees hosts it locally. The
          model's name is the file name.
        </p>
        <LocalModelPicker
          path={value.modelPath}
          onChange={(p) => onChange({ modelPath: p, model: modelNameFromPath(p) })}
        />
      </>
    );
  }
  return (
    <>
      <label>
        Provider
        <select
          aria-label="Cloud provider"
          value={value.provider}
          onChange={(e) => onChange({ provider: e.target.value as ProviderKind })}
        >
          <option value="openai">OpenAI</option>
          <option value="anthropic">Anthropic</option>
        </select>
      </label>
      <label>
        Base URL
        <input
          aria-label="Cloud provider base URL"
          value={value.baseUrl}
          onChange={(e) => onChange({ baseUrl: e.target.value })}
        />
      </label>
      <label>
        API key
        <input
          aria-label="Cloud provider API key"
          type="password"
          value={value.apiKey}
          onChange={(e) => onChange({ apiKey: e.target.value })}
        />
      </label>
      <label>
        Model
        <input
          aria-label="Cloud provider model"
          data-testid="cloud-model-name"
          value={value.model}
          onChange={(e) => onChange({ model: e.target.value })}
          placeholder="e.g. gpt-4, claude-3-opus"
        />
      </label>
    </>
  );
}