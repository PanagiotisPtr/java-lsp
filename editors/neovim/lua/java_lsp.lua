-- One client per workspace so Java, Kotlin and Scala see the same unsaved files.
local M, state, active = {}, {}, {}
local edits = require("java_lsp.edits")
local api = vim.api

local function invoke(c, method, ...)
  if vim.fn.has("nvim-0.11") == 1 then return c[method](c, ...) end
  return c[method](...)
end

local function report(err)
  vim.notify(type(err) == "table" and err.message or tostring(err), vim.log.levels.ERROR)
end

function M.root(buf)
  local file = api.nvim_buf_get_name(buf)
  local project, source, settings, idea, eclipse
  for dir in vim.fs.parents(file) do
    local function has(name) return vim.uv.fs_stat(dir .. "/" .. name) ~= nil end
    if has("settings.gradle") or has("settings.gradle.kts") or has("build.sbt") then return dir end
    if has("pom.xml") then project = dir end
    if not project and (has("build.gradle") or has("build.gradle.kts")) then project = dir end
    if not project and not eclipse and has(".classpath") then
      if has(".project") then eclipse = dir else project = dir end
    end
    if not idea and has(".idea/modules.xml") then idea = dir end
    if not settings and (has(".vscode/settings.json") or has(vim.fs.basename(dir) .. ".iml")) then settings = dir end
    if vim.fs.basename(dir) == "src" then source = vim.fs.dirname(dir) end
    if eclipse and (has(".metadata") or has(".git")) then return project or idea or dir end
    if has(".git") then return project or idea or settings or dir end
  end
  return project or idea or eclipse or settings or source or vim.fs.dirname(file)
end

local function client_for(buf)
  return vim.lsp.get_clients({ bufnr = buf or 0, name = "java-lsp" })[1]
end

function M.status(buf)
  local c = client_for(buf)
  return c and (active[c.id] or state[c.id]) or ""
end

local function preview(err, edit, ctx)
  if err then return report(err) end
  if edit then
    local ok, reason = pcall(edits.preview, ctx.client_id, edit)
    if not ok then report(reason) end
  end
end

local function request(buf, method, params, callback)
  local client = assert(client_for(buf), "No java-lsp attached")
  invoke(client, "request", method, params, callback or preview, buf)
end

local function execute(buf, command, args)
  request(buf, "workspace/executeCommand", { command = "javaLsp." .. command, arguments = args },
    function(err) if err then report(err) end end)
end

local function explain(err, model, ctx)
  if err then return report(err) end
  if not model or api.nvim_get_current_buf() ~= ctx.bufnr then return end
  local lines = { "Java " .. model.release }
  local function line(label, value)
    if type(value) == "string" then table.insert(lines, label .. "  " .. value) end
  end
  line("Target", model.target)
  line("Scope", model.scope)
  line("JDK", model.jdk)
  line("Class", model.className)
  line("Module", model.dependencyModule)
  line("Origin", model.origin)
  line("Artifact", model.coordinates)
  line("Archive", model.archive)
  local function source(loc)
    if type(loc) == "table" then
      line("Source", vim.uri_to_fname(loc.uri) .. ":" .. (loc.range.start.line + 1))
    end
  end
  source(model.source)
  if model.ambiguous then
    table.insert(lines, "Duplicate declarations")
    for _, loc in ipairs(model.sourceCandidates) do source(loc) end
  elseif type(model.origin) ~= "string" then
    table.insert(lines, "No matching class in this target")
  end
  for _, path in ipairs(model.shadowed) do line("Shadowed", path) end
  if model.stale then table.insert(lines, "Build model is stale") end
  if model.incomplete then table.insert(lines, "Classpath is incomplete") end
  if type(model.unresolved) == "table" then
    for _, item in ipairs(model.unresolved) do line("Unresolved", item) end
  end
  vim.lsp.util.open_floating_preview(lines, "text", { focus_id = "java-lsp-project", border = "single" })
end

local completion_group = api.nvim_create_augroup("JavaLspCompletion", { clear = true })

local function attach(c, buf)
  -- Built-in insert completion replaces only the prefix. Check the original
  -- suffix before snippet expansion or additional edits move the cursor.
  api.nvim_clear_autocmds({ group = completion_group, buffer = buf })
  api.nvim_create_autocmd("CompleteDonePre", {
    group = completion_group, buffer = buf,
    callback = function()
      local data = vim.v.completed_item.user_data
      if type(data) ~= "table" then return end
      local lsp = vim.tbl_get(data, "nvim", "lsp")
      if not lsp or (lsp.client_id and lsp.client_id ~= c.id) then return end
      local suffix = vim.tbl_get(lsp, "completion_item", "data", "javaLspSuffix")
      if type(suffix) ~= "string" then return end
      local row, col = unpack(api.nvim_win_get_cursor(0))
      if api.nvim_get_current_line():sub(col + 1, col + #suffix) ~= suffix then return end
      -- Neovim 0.10 omnifunc inserts only the plain word.
      local item, word = lsp.completion_item, vim.v.completed_item.word
      local snippet = not vim.lsp.completion and item.insertTextFormat == 2
      local start = snippet and col - #word or col
      if snippet and api.nvim_get_current_line():sub(start + 1, col) ~= word then return end
      if start < col or #suffix > 0 then
        api.nvim_buf_set_text(buf, row - 1, start, row - 1, col + #suffix, { "" })
      end
      if not vim.lsp.completion and item.additionalTextEdits then
        vim.lsp.util.apply_text_edits(item.additionalTextEdits, buf, c.offset_encoding)
      end
      if snippet then vim.snippet.expand(item.data.javaLspSnippet or item.insertText or item.textEdit.newText) end
    end,
  })
  -- Keep mappings installed by the user's configuration.
  api.nvim_buf_call(buf, function()
    if vim.fn.maparg("gd", "n") == "" then
      vim.keymap.set("n", "gd", vim.lsp.buf.definition, { buffer = buf, desc = "Go to definition" })
    end
  end)
  local function cmd(name, fn, nargs, complete)
    api.nvim_buf_create_user_command(buf, "JavaLsp" .. name, fn, { nargs = nargs or 0, force = true, complete = complete })
  end
  cmd("Status", function() vim.notify(M.status(buf)) end)
  cmd("Reload", function() execute(buf, "reload") end)
  cmd("Offline", function(arg)
    assert(arg.args == "on" or arg.args == "off", "Expected on or off")
    execute(buf, "offline", { arg.args == "on" })
  end, 1)
  cmd("Trust", function() execute(buf, "trust", { vim.uri_from_fname(c.config.root_dir) }) end)
  cmd("Undo", function()
    local ok, err = pcall(edits.undo, c.id)
    if not ok then report(err) end
  end)
  for name, spec in pairs({
    Rename = { "textDocument/rename", "newName", "New name" },
    Move = { "javaLsp/move", "newPackage", "Destination package" },
  }) do
    cmd(name, function(arg)
      local params = vim.lsp.util.make_position_params(0, "utf-16")
      local function run(value)
        if not value or value == "" then return end
        params[spec[2]] = value
        request(buf, spec[1], params)
      end
      if arg.args ~= "" then run(arg.args) else vim.ui.input({ prompt = spec[3] .. " " }, run) end
    end, "?")
  end
  local function current_position()
    local params = vim.lsp.util.make_position_params(0, "utf-16")
    params.version = vim.lsp.util.buf_versions[buf]
    return params
  end
  cmd("Explain", function(arg)
    local params = current_position()
    if arg.args ~= "" then params.className = arg.args end
    request(buf, "javaLsp/projectModel", params, explain)
  end, "?")
  for name, kind in pairs({
    OrganizeImports = "source.organizeImports",
    AddMissingImports = "source.addMissingImports",
  }) do
    cmd(name, function()
      local params = current_position()
      request(buf, "textDocument/codeAction", {
        textDocument = params.textDocument,
        range = { start = params.position, ["end"] = params.position },
        context = { only = { kind }, diagnostics = {} },
      }, function(err, actions, ctx)
        if err then return report(err) end
        local action = actions and actions[1]
        if not action then return vim.notify("No import changes available") end
        preview(nil, action.edit, ctx)
      end)
    end)
  end
  cmd("Inline", function() request(buf, "javaLsp/inline", current_position()) end)
  cmd("Generate", function(arg)
    local args = arg.fargs
    local params = current_position()
    params.kind = args[1]
    if params.kind == "delegate" then
      if not args[2] then return report("Expected a delegate field name") end
      params.fields = { args[2] }
      if args[3] then params.methods = vim.list_slice(args, 3) end
    elseif params.kind == "implement" or params.kind == "override" then
      if args[2] then params.methods = vim.list_slice(args, 2) end
    elseif args[2] then
      params.fields = vim.list_slice(args, 2)
    end
    request(buf, "javaLsp/generate", params)
  end, "+", function(lead, line)
    if line:match("JavaLspGenerate%s+%S+%s") then return {} end
    return vim.tbl_filter(function(s) return vim.startswith(s, lead) end, {
      "accessors", "all", "constructor", "delegate", "equalsHashCode", "getters",
      "implement", "override", "setters", "toString",
    })
  end)
  api.nvim_buf_create_user_command(buf, "JavaLspExtract", function(arg)
    local first, last = api.nvim_buf_get_mark(buf, "<"), api.nvim_buf_get_mark(buf, ">")
    if arg.range == 0 or first[1] ~= arg.line1 or last[1] ~= arg.line2 or vim.fn.visualmode() ~= "v" then
      return report("Select an expression or complete statements with v")
    end
    if #arg.fargs > 2 then return report("Expected an extraction kind and optional name") end
    local params = vim.lsp.util.make_given_range_params(first, last, buf, "utf-16")
    params.kind, params.name = arg.fargs[1], arg.fargs[2]
    if arg.bang then
      if params.kind ~= "parameter" then return report("Only parameter extraction supports a forwarding overload") end
      params.delegate = true
    end
    params.version = vim.lsp.util.buf_versions[buf]
    request(buf, "javaLsp/extract", params)
  end, { range = true, bang = true, nargs = "+", force = true, complete = function(lead)
    return vim.tbl_filter(function(s) return vim.startswith(s, lead) end, { "variable", "constant", "method", "parameter" })
  end })
  cmd("ExtractInterface", function(arg)
    local params = current_position()
    params.kind = "interface"
    if #arg.fargs > 1 then params.methods = vim.list_slice(arg.fargs, 2) end
    local function run(name)
      if not name or name == "" then return end
      params.name = name
      request(buf, "javaLsp/extract", params)
    end
    if #arg.fargs > 0 then run(arg.fargs[1]) else vim.ui.input({ prompt = "Interface name " }, run) end
  end, "*")
  cmd("ChangeSignature", function(arg)
    local params = vim.lsp.util.make_position_params(0, "utf-16")
    request(buf, "javaLsp/prepareChangeSignature", params, function(err, result)
      if err then return report(err) end
      local function run(value)
        if not value then return end
        local ok, items = pcall(vim.json.decode, value)
        if not ok then return report(items) end
        params.parameters = items
        params.version = result.version
        request(buf, "javaLsp/changeSignature", params)
      end
      if arg.args ~= "" then return run(arg.args) end
      local defaults = {}
      for _, p in ipairs(result.parameters) do
        table.insert(defaults, { index = p.index, name = p.name })
      end
      vim.ui.input({ prompt = result.name .. " parameters (JSON) ", default = vim.json.encode(defaults) }, run)
    end)
  end, "*")
end

-- The server announces the exact file before returning its Location.
-- A cache path alone cannot tell us which client owns the classpath.
local owners = {}
local function dependency(buf, before)
  local name = api.nvim_buf_get_name(buf)
  local ext = name:match("/java%-lsp/sources%-v%d+/%x+/[^/]+%.(%w+)$")
    or name:match("/java%-lsp/sources%-v%d+/%x+%.(%w+)$")
  local ft = ({ java = "java", kt = "kotlin", scala = "scala" })[ext]
  if not ft then return false end
  local bo = vim.bo[buf]
  bo.swapfile, bo.modeline = false, false
  if not before then
    bo.readonly, bo.modifiable = true, false
    if bo.filetype ~= ft then bo.filetype = ft end
    local owner = owners[vim.uv.fs_realpath(name) or name]
    if owner and not vim.lsp.buf_is_attached(buf, owner) and vim.lsp.get_client_by_id(owner) then
      vim.lsp.buf_attach_client(buf, owner)
    end
  end
  return true
end

function M.start(buf, opts)
  opts = opts or {}
  if vim.bo[buf].buftype ~= "" or api.nvim_buf_get_name(buf) == "" or dependency(buf) then return end
  local root = opts.root_dir or M.root(buf)
  if type(root) == "function" then root = root(buf) end
  if not root then return end
  local caps = vim.lsp.protocol.make_client_capabilities()
  caps.textDocument.completion.completionItem.snippetSupport = vim.snippet ~= nil
  caps.workspace.workspaceEdit = { documentChanges = true, resourceOperations = { "rename", "create" }, failureHandling = "undo" }
  caps.experimental = { javaLsp = {
    previewWorkspaceEdits = true, completionEdits = true, legacySnippets = vim.lsp.completion == nil,
    dependencyBuffers = true,
  } }
  return vim.lsp.start({
    name = "java-lsp",
    cmd = { opts.executable or "java-lsp", "--stdio" },
    root_dir = vim.fs.normalize(root),
    init_options = opts.init_options,
    -- A request from a Java buffer must also see the last Kotlin or Scala edit.
    flags = { debounce_text_changes = 0 },
    capabilities = caps,
    on_attach = attach,
    commands = {
      ["javaLsp.previewWorkspaceEdit"] = function(cmd, ctx)
        local ok, err = pcall(edits.preview, ctx.client_id, cmd.arguments[1], cmd.arguments[2])
        if not ok then report(err) end
      end,
    },
    on_exit = function(_, _, id)
      state[id], active[id] = nil, nil
      edits.clear(id)
      for path, client in pairs(owners) do
        if client == id then owners[path] = nil end
      end
    end,
    handlers = {
      ["javaLsp/dependency"] = function(_, p, ctx)
        local path = vim.uri_to_fname(p.uri)
        owners[vim.uv.fs_realpath(path) or path] = ctx.client_id
        local buf = vim.fn.bufnr(path)
        if buf > 0 and api.nvim_buf_is_loaded(buf) then dependency(buf) end
      end,
      ["window/showMessageRequest"] = function(_, p)
        local choice = vim.fn.confirm(p.message, "&Local analysis only\n&Trust and import", 1)
        return p.actions[choice] or vim.NIL
      end,
      ["$/progress"] = function(err, p, ctx, config)
        local v = p.value
        if type(v) == "table" then
          active[ctx.client_id] = v.kind ~= "end" and (v.message or v.title) or nil
          vim.cmd("redrawstatus")
        end
        return vim.lsp.handlers["$/progress"](err, p, ctx, config)
      end,
      ["window/logMessage"] = function(err, p, ctx, config)
        state[ctx.client_id] = p.message
        vim.cmd("redrawstatus")
        return vim.lsp.handlers["window/logMessage"](err, p, ctx, config)
      end,
      ["textDocument/rename"] = preview,
    },
  }, {
    bufnr = buf,
    reuse_client = function(client, config)
      return client.name == config.name and client.config.root_dir == config.root_dir
    end,
  })
end

function M.setup(opts)
  local group = api.nvim_create_augroup("JavaLsp", { clear = true })
  api.nvim_create_autocmd("FileType", {
    group = group,
    pattern = { "java", "kotlin", "scala" },
    callback = function(event) M.start(event.buf, opts) end,
  })
end

api.nvim_create_autocmd({ "BufReadPre", "BufReadPost" }, {
  group = api.nvim_create_augroup("JavaLspSources", { clear = true }),
  pattern = { "*.java", "*.kt", "*.scala" },
  callback = function(event) dependency(event.buf, event.event == "BufReadPre") end,
})

return M
