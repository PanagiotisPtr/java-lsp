-- Exercise the user-facing mapping. One keystroke must open the final document.
local config = vim.json.decode(table.concat(vim.fn.readfile(arg[1]), "\n"))
vim.opt.runtimepath:prepend(vim.fn.getcwd() .. "/editors/neovim")
vim.opt.hidden, vim.opt.swapfile = true, false
vim.cmd("filetype on")
local api = vim.api
local prompts = 0
vim.fn.confirm = function(message, _, default)
  assert(message:match("Trust") and default == 1, message)
  prompts = prompts + 1
  return config.allow and 2 or 1
end
require("java_lsp").setup({ executable = config.binary, init_options = config.options })
vim.cmd("edit " .. vim.fn.fnameescape(config.doc))
local buf = api.nvim_get_current_buf()
assert(vim.wait(10000, function() return vim.fn.maparg("gd", "n") ~= "" end, 10), "No gd mapping")
local client = assert(vim.lsp.get_clients({bufnr = buf, name = "java-lsp"})[1])
local opened, navigating = {}, false
api.nvim_create_autocmd("BufEnter", { callback = function(e)
  if navigating then table.insert(opened, api.nvim_buf_get_name(e.buf)) end
end })
for i, case in ipairs(config.cases) do
  local from, filename, ft, target, token, context, number = unpack(case)
  if type(context) == "table" then
    vim.cmd("edit " .. vim.fn.fnameescape(client.config.root_dir .. "/" .. context.doc))
    assert(vim.lsp.buf_is_attached(api.nvim_get_current_buf(), client.id))
    context = nil
  elseif not context then
    api.nvim_set_current_buf(buf)
  end
  if context ~= "" then
    api.nvim_win_set_cursor(0, {1, 0})
    assert(vim.fn.search([[\V]] .. (context or from), "Wc") ~= 0, context or from)
  end
  local source = api.nvim_get_current_buf()
  local pos = api.nvim_win_get_cursor(0)
  local col = assert(api.nvim_get_current_line():find(from, pos[2] + 1, true), from)
  api.nvim_win_set_cursor(0, {pos[1], col - 1})
  local time = vim.uv.hrtime()
  navigating = true
  api.nvim_feedkeys("gd", "x", false)
  local other
  if i == 1 then
    -- A second overlay can arrive during indexing, trust or the source download.
    other = api.nvim_create_buf(true, false)
    api.nvim_buf_set_name(other, config.doc .. ".pending.kt")
    vim.bo[other].filetype = "kotlin"
    assert(vim.lsp.buf_is_attached(other, client.id))
    api.nvim_buf_set_lines(other, 0, -1, false, { "class Pending" })
    -- 0.10 schedules semantic token activation on attach.
    vim.schedule(function()
      if vim.fn.has("nvim-0.11") == 0 then vim.lsp.semantic_tokens.stop(other, client.id) end
      api.nvim_buf_delete(other, { force = true })
      other = nil
    end)
  end
  assert(vim.wait(20000, function() return not other and api.nvim_get_current_buf() ~= source end, 10), "No definition for " .. from)
  navigating = false
  local path = api.nvim_buf_get_name(0)
  local cursor = api.nvim_win_get_cursor(0)
  local line = api.nvim_get_current_line()
  assert(#opened == i and opened[i] == path, vim.inspect(opened))
  assert(vim.fs.basename(path) == filename and vim.bo.filetype == ft, from .. " opened " .. path .. " as " .. vim.bo.filetype)
  assert(line:find(target, 1, true), from .. " landed on " .. line)
  if token then assert(line:sub(cursor[2] + 1):sub(1, #token) == token, from .. " " .. vim.inspect(cursor) .. line) end
  assert(vim.bo.readonly and not vim.bo.modifiable and not vim.bo.swapfile and not vim.bo.modeline)
  if number then assert(cursor[1] == number, vim.inspect(cursor)) end
  local clients = vim.lsp.get_clients({bufnr = 0})
  assert(#clients == 1 and clients[1].id == client.id and vim.fn.maparg("gd", "n") ~= "", path)
  assert(#vim.lsp.get_clients({name = "java-lsp"}) == 1)
  assert(vim.fn.getfperm(path) == "r--------", path)
  io.stdout:write(string.format("  %s -> %s:%d (%d ms)\n", from, filename, cursor[1], (vim.uv.hrtime() - time) / 1e6))
end
assert(prompts == config.prompts, "Unexpected prompts " .. prompts)
vim.fn.writefile(opened, config.report)
if vim.fn.has("nvim-0.11") == 1 then client:stop() else client.stop() end
assert(vim.wait(5000, function() return vim.lsp.get_client_by_id(client.id) == nil end, 10), "Client shutdown")
