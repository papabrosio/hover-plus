import { codexPresets, icon, option, safe } from "./layout.js";

// Each harness keeps its own model. Gemini has fixed models chosen as a harness.
const harnesses = {
  codex: { name: "Codex", cli: true, list: true, presets: codexPresets },
  claude: {
    name: "Claude",
    cli: true,
    list: false,
    aliases: { opus: "Opus", sonnet: "Sonnet", haiku: "Haiku" },
  },
  openai: { name: "OpenAI API", list: true },
  anthropic: { name: "Anthropic API", list: true },
  local: { name: "Local", list: true },
  compatible: { name: "Compatible API", list: true },
  kilo: { name: "Kilo", list: true },
};

export const hasModelChoice = (prefs) => !!harnesses[prefs.vessel];

const presetChoice = (prefs) =>
  prefs.vessel === "codex" &&
  prefs.codex_preset &&
  prefs.codex_preset !== "standard"
    ? prefs.codex_preset
    : "";

export function modelLabel(prefs) {
  const harness = harnesses[prefs.vessel];
  if (!harness) return "";
  const preset = presetChoice(prefs);
  if (preset) return codexPresets[preset];
  return prefs[prefs.vessel + "_model"] || harness.name + " CLI default";
}

export function modelPicker(dialog, prefs, listModels, apply) {
  const harness = harnesses[prefs.vessel];
  if (dialog.open || !harness) return;
  const model = prefs[prefs.vessel + "_model"] || "";
  const preset = presetChoice(prefs);
  const extras = { ...harness.presets, ...harness.aliases };
  delete extras.standard;
  const current = preset || (Object.hasOwn(extras, model) ? model : model ? `model:${model}` : "default");
  dialog.innerHTML = `<form method="dialog" class="model-dialog">
    <h2 id="model-chat-title">${safe(harness.name)} model</h2>
    <label for="model-chat-choice">Model</label>
    <div class="choice"><select id="model-chat-choice">
      ${harness.cli ? option("default", harness.name + " CLI default") : ""}
      ${Object.entries(extras)
        .map(([key, label]) => option(key, label))
        .join("")}
      ${model && !(Object.hasOwn(extras, model)) ? option(`model:${model}`, model) : ""}
      ${option("custom", "Enter a model ID…")}
    </select>${icon("caret-down")}</div>
    <label hidden>Model ID<input id="model-chat-custom" maxlength="180" spellcheck="false" autocomplete="off" value="${safe(model)}"></label>
    ${harness.list ? `<button type="button" class="soft" id="model-chat-list">Load models</button>` : ""}
    <p class="dialog-detail" id="model-chat-note" role="status"></p>
    <div class="button-row"><button class="soft push" type="button" value="cancel">Cancel</button><button class="primary" type="submit" value="apply">Use model</button></div>
  </form>`;
  const form = dialog.querySelector("form");
  const select = form.querySelector("select");
  const custom = form.querySelector("input");
  const load = form.querySelector("#model-chat-list");
  const note = form.querySelector("#model-chat-note");
  const save = form.querySelector('[value="apply"]');
  form.querySelector('[value="cancel"]').onclick = () => dialog.close();
  select.value = current;
  select.onchange = () => {
    const isCustom = select.value === "custom";
    custom.closest("label").hidden = !isCustom;
    custom.required = isCustom;
    if (isCustom) custom.focus();
  };
  if (load)
    load.onclick = async () => {
      load.disabled = true;
      note.textContent = "Looking up models…";
      try {
        const { models } = await listModels();
        if (!form.isConnected) return;
        const present = new Set([...select.options].map((item) => item.value));
        for (const name of models || []) {
          const id = `model:${name}`;
          if (!present.has(id)) {
            select.lastElementChild.insertAdjacentHTML(
              "beforebegin",
              option(id, name),
            );
            present.add(id);
          }
        }
        note.textContent = models?.length
          ? ""
          : "No model list returned. Enter a model ID if you know it.";
      } catch (error) {
        if (form.isConnected) note.textContent = String(error?.message || error);
      } finally {
        load.disabled = false;
      }
    };
  form.onsubmit = async (event) => {
    event.preventDefault();
    if (save.disabled) return;
    const id = select.value;
    save.disabled = true;
    note.textContent = "";
    try {
      if (harness.presets && Object.hasOwn(harness.presets, id)) await apply("vessel", id);
      else
        await apply(
          "model",
          id === "custom"
            ? custom.value.trim()
            : id.startsWith("model:")
              ? id.slice(6)
              : id === "default"
                ? ""
                : id,
        );
      dialog.close();
    } catch (error) {
      note.textContent = String(error?.message || error);
    } finally {
      save.disabled = false;
    }
  };
  dialog.setAttribute("aria-labelledby", "model-chat-title");
  dialog.onclose = () => {
    dialog.removeAttribute("aria-labelledby");
    dialog.replaceChildren();
  };
  dialog.showModal();
}
