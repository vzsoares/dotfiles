-- Corretor ortográfico (pt-BR) + gramática.
--
-- Dictionary: nvim/spell/pt.utf-8.spl — the VERO dictionary, which self-reports
-- as "NAME Brazilian Portuguese". Note nvim's built-in downloader CANNOT fetch
-- it: it asks the mirror for `<spelllang>.utf-8.spl`, so `pt_br` becomes a 404.
-- The file that exists upstream is `pt.utf-8.spl`, and Vim strips the region
-- when resolving 'spelllang', so `pt_br` resolves to it once the file is there.
-- :SpellFetchPtBr re-downloads it (e.g. on a fresh machine).

local M = {}

local SPELL_URL = "https://ftp.nluug.nl/pub/vim/runtime/spell/pt.utf-8.spl"
local SPELL_DIR = vim.fn.stdpath("config") .. "/spell"

-- Cycled by <leader>tl. Each mode drives BOTH engines: the built-in speller
-- ('spelllang') and the LTeX+ grammar server (ltex.language), so they never
-- disagree about what language you're writing.
--
-- "both" is the default: 'spelllang' accepts a word valid in either language,
-- which is what you want when switching between pt and en without ceremony.
-- Real typos are still caught -- "recieve"/"teh" fail in both dictionaries.
-- Its ltex code is "auto"; LTeX's bundled checker has no Ngram data, so
-- detection is "less accurate" per upstream. Pin pt/en explicitly when the
-- grammar feedback actually matters.
local LANGS = {
  { spell = "pt_br,en_us", ltex = "auto",  label = "pt-BR + en-US" },
  { spell = "pt_br",       ltex = "pt-BR", label = "pt-BR" },
  { spell = "en_us",       ltex = "en-US", label = "en-US" },
}

-- Choices survive restarts. Kept in stdpath("state") rather than the repo: it's
-- per-machine runtime state, not configuration to sync between the two boxes.
local STATE_FILE = vim.fn.stdpath("state") .. "/zenha-spell.json"

--- @class SpellState
--- @field lang_idx integer index into LANGS
--- @field enabled boolean off until toggled with <leader>ts
local state = { lang_idx = 1, enabled = false }

local function load_state()
  local f = io.open(STATE_FILE, "r")
  if not f then
    return
  end
  local raw = f:read("*a")
  f:close()
  local ok, data = pcall(vim.json.decode, raw)
  if ok and type(data) == "table" then
    if type(data.lang_idx) == "number" and LANGS[data.lang_idx] then
      state.lang_idx = data.lang_idx
    end
    if type(data.enabled) == "boolean" then
      state.enabled = data.enabled
    end
  end
end

local function save_state()
  local ok, encoded = pcall(vim.json.encode, state)
  if not ok then
    return
  end
  local f = io.open(STATE_FILE, "w")
  if not f then
    return
  end
  f:write(encoded)
  f:close()
end

load_state()

-- Restore. `vim.opt` behaves like :set -- it writes the window-local value AND
-- the default new windows inherit, so the restored choice applies everywhere,
-- not just whichever window happens to exist at startup.
vim.opt.spelllang = LANGS[state.lang_idx].spell
vim.opt.spell = state.enabled
-- Split camelCase/PascalCase into words, so identifiers in code don't drown the
-- checker in false positives when spell is on in a source file.
vim.opt.spelloptions = "camel"

--- Is the word under the cursor misspelled?
--- @return string|nil the bad word, or nil
local function bad_word_under_cursor()
  if not vim.wo.spell then
    return nil
  end
  local cword = vim.fn.expand("<cword>")
  if cword == "" then
    return nil
  end
  -- spellbadword({word}) checks that exact string, unlike the argument-less
  -- form, which would also match a bad word *after* the cursor and make F4
  -- act on something the cursor isn't on.
  local res = vim.fn.spellbadword(cword)
  return res[1] ~= "" and res[1] or nil
end

--- Suggestion picker for the word under the cursor.
--- Replacement goes through `{count}z=` rather than a manual substitution, so
--- Vim handles the edit (position, case, multibyte) exactly as it would natively.
--- @return boolean handled
function M.suggest()
  local word = bad_word_under_cursor()
  if not word then
    return false
  end

  local suggestions = vim.fn.spellsuggest(word, 15)
  if vim.tbl_isempty(suggestions) then
    vim.notify("Sem sugestões para '" .. word .. "'", vim.log.levels.INFO)
    return true
  end

  vim.ui.select(suggestions, {
    prompt = "Sugestões para '" .. word .. "':",
    format_item = function(item)
      return item
    end,
  }, function(choice, idx)
    if not choice then
      return
    end
    vim.cmd("normal! " .. idx .. "z=")
  end)
  return true
end

--- <F4>: fix whatever is under the cursor. A misspelling takes priority; when
--- there isn't one (or spell is off) this falls through to the LSP code action
--- that <F4> has always done.
function M.smart_action()
  if M.suggest() then
    return
  end
  vim.lsp.buf.code_action()
end

--- Map a 'spelllang' value to the BCP-47 code LTeX expects, so the two are
--- never describing different languages. Falls back to "auto" for anything
--- unrecognised (including multi-language lists, which LTeX can't express).
--- @param spelllang string
--- @return string
local function ltex_code_for(spelllang)
  for _, mode in ipairs(LANGS) do
    if mode.spell == spelllang then
      return mode.ltex
    end
  end
  if spelllang:find(",") then
    return "auto"
  end
  local lang, region = spelllang:match("^(%a+)_(%a+)$")
  if lang and region then
    return lang:lower() .. "-" .. region:upper()
  end
  return "auto"
end

--- Push a language to any running LTeX+ client, so grammar follows the speller.
--- @param code string BCP-47 code, or "auto"
local function set_ltex_language(code)
  for _, client in ipairs(vim.lsp.get_clients({ name = "ltex_plus" })) do
    client.settings = vim.tbl_deep_extend("force", client.settings or {}, { ltex = { language = code } })
    client:notify("workspace/didChangeConfiguration", { settings = client.settings })
  end
end

--- Start or stop the LTeX+ server to match the persisted choice. Stopping it is
--- deliberate: it still publishes diagnostics with `ltex.enabled = false`.
function M.apply_grammar()
  vim.lsp.enable("ltex_plus", state.enabled)
end

-- <leader>tl pushes the language itself, but 'spelllang' can also change via
-- :set, a modeline or another plugin. OptionSet catches those so grammar never
-- silently checks a different language than the speller. (It does not fire
-- during startup -- LspAttach below covers that case.)
vim.api.nvim_create_autocmd("OptionSet", {
  group = vim.api.nvim_create_augroup("zenha.spell.sync", { clear = true }),
  pattern = "spelllang",
  callback = function()
    set_ltex_language(ltex_code_for(vim.v.option_new))
  end,
  desc = "Keep ltex.language in sync with 'spelllang'",
})

--- Give a newly attached LTeX+ client the speller's current language.
vim.api.nvim_create_autocmd("LspAttach", {
  group = vim.api.nvim_create_augroup("zenha.spell.ltex", { clear = true }),
  callback = function(args)
    local client = vim.lsp.get_client_by_id(args.data.client_id)
    if not client or client.name ~= "ltex_plus" then
      return
    end
    set_ltex_language(ltex_code_for(vim.bo.spelllang))
  end,
  desc = "Sync ltex.language on attach",
})

--- Toggle spell for the current window.
function M.toggle()
  local on = not vim.wo.spell
  vim.opt.spell = on
  vim.wo.spell = on
  state.enabled = on
  save_state()
  M.apply_grammar()
  vim.notify(
    ("Corretor ortográfico: %s · gramática: %s (%s)"):format(
      on and "ON" or "OFF",
      on and "ON" or "OFF",
      vim.bo.spelllang
    ),
    vim.log.levels.INFO
  )
end

--- Cycle both engines: pt+en -> pt -> en. Enables spell if it was off, since
--- changing the language while off gives no visible feedback.
function M.cycle_lang()
  local current = vim.bo.spelllang
  local idx = 1
  for i, l in ipairs(LANGS) do
    if l.spell == current then
      idx = i % #LANGS + 1
      break
    end
  end
  local mode = LANGS[idx]
  vim.opt.spelllang = mode.spell
  vim.opt.spell = true
  vim.wo.spell = true
  state.lang_idx = idx
  state.enabled = true
  save_state()
  M.apply_grammar()
  set_ltex_language(mode.ltex)
  vim.notify(
    ("Idioma: %s  (gramática: %s)"):format(mode.label, mode.ltex),
    vim.log.levels.INFO
  )
end

--- Fetch the dictionary. Needed once per machine if spell/ isn't committed.
function M.fetch_dict()
  vim.fn.mkdir(SPELL_DIR, "p")
  local out = SPELL_DIR .. "/pt.utf-8.spl"
  vim.notify("Baixando dicionário pt-BR…", vim.log.levels.INFO)
  vim.system({ "curl", "-fsSL", "--max-time", "120", "-o", out, SPELL_URL }, {}, function(res)
    vim.schedule(function()
      if res.code == 0 then
        vim.notify("Dicionário pt-BR instalado em " .. out, vim.log.levels.INFO)
        vim.cmd("silent! setlocal spelllang=" .. vim.bo.spelllang)
      else
        vim.notify("Falha ao baixar o dicionário: " .. (res.stderr or ""), vim.log.levels.ERROR)
      end
    end)
  end)
end

vim.api.nvim_create_user_command("SpellFetchPtBr", M.fetch_dict, {
  desc = "Download the pt-BR spell dictionary",
})

-- 'spell' is window-local, so reapply the choice whenever a filetype loads.
vim.api.nvim_create_autocmd("FileType", {
  group = vim.api.nvim_create_augroup("zenha.spell", { clear = true }),
  pattern = "*",
  callback = function()
    vim.opt_local.spell = state.enabled
  end,
  desc = "Apply the persisted spell on/off choice to every filetype",
})

vim.keymap.set("n", "<leader>ts", M.toggle, { desc = "Toggle corretor ortográfico" })
vim.keymap.set("n", "<leader>tl", M.cycle_lang, { desc = "Cycle spell language (pt_br/en_us/both)" })
-- <F4> itself is bound in plugins/code.lua, where the LSP keymaps live, so the
-- LSP config can't clobber it by load order.

return M
