-- Previews never write a file. Existing file contents stay in buffers.
-- Publishing a new file uses a no-overwrite link, as does a move.
local M, undo = {}, {}
local api, uv = vim.api, vim.uv
local function lines(buf) return api.nvim_buf_get_lines(buf, 0, -1, false) end
local function stamp(path)
  local s = uv.fs_lstat(path)
  if s then return { s.type, s.dev, s.ino, s.mtime, s.ctime, s.size } end
end

local function capture(doc)
  doc.tick = api.nvim_buf_get_changedtick(doc.buf)
  doc.disk = stamp(doc.from)
end

local function plan(edit)
  local docs, order = {}, {}
  local function document(uri)
    if not docs[uri] then
      local buf = vim.uri_to_bufnr(uri)
      vim.fn.bufload(buf)
      local name = api.nvim_buf_get_name(buf)
      local doc = { buf = buf, from = name, to = name, before = lines(buf), modified = vim.bo[buf].modified }
      capture(doc)
      docs[uri] = doc
      table.insert(order, doc)
    end
    return docs[uri]
  end
  for _, change in ipairs(edit.documentChanges or {}) do
    if change.kind == "rename" then
      document(change.oldUri).to = vim.uri_to_fname(change.newUri)
    else
      assert(change.textDocument, "Unsupported resource operation")
      local doc = document(change.textDocument.uri)
      local v = change.textDocument.version
      if type(v) == "number" then
        assert(vim.lsp.util.buf_versions[doc.buf] == v, "Document version changed")
      else
        assert(not doc.modified, "Closed document has local changes")
      end
      doc.edits = change.edits
    end
  end
  for uri, edits in pairs(edit.changes or {}) do document(uri).edits = edits end
  assert(#order > 0, "No changes")
  local diff = (vim.text and vim.text.diff) or vim.diff
  local output = { "Apply [a]   Cancel [q]   Undo after applying [:JavaLspUndo]", "" }
  for _, doc in ipairs(order) do
    doc.after = doc.before
    if doc.edits then
      local tmp = api.nvim_create_buf(false, true)
      api.nvim_buf_set_lines(tmp, 0, -1, false, doc.before)
      local ok, err = pcall(vim.lsp.util.apply_text_edits, doc.edits, tmp, "utf-16")
      doc.after = lines(tmp)
      api.nvim_buf_delete(tmp, { force = true })
      assert(ok, err)
    end
    table.insert(output, "--- " .. vim.fn.fnamemodify(doc.from, ":~:."))
    table.insert(output, "+++ " .. vim.fn.fnamemodify(doc.to, ":~:."))
    local delta = diff(table.concat(doc.before, "\n") .. "\n", table.concat(doc.after, "\n") .. "\n",
      { ctxlen = 3 })
    vim.list_extend(output, vim.split(delta, "\n", { plain = true }))
  end
  return order, output
end

local function validate(doc)
  local buf = doc.buf
  assert(api.nvim_buf_is_loaded(buf) and api.nvim_buf_get_name(buf) == doc.from
      and api.nvim_buf_get_changedtick(buf) == doc.tick and vim.deep_equal(doc.disk, stamp(doc.from)),
    "Document changed, request a new preview")
  assert(vim.bo[buf].modifiable and not vim.bo[buf].readonly, "Read-only buffer")
  if doc.from ~= doc.to then
    assert(doc.disk and doc.disk[1] == "file", "Save the source before moving it")
    assert(not uv.fs_lstat(doc.to), "Destination already exists")
    for _, b in ipairs(api.nvim_list_bufs()) do
      if api.nvim_buf_get_name(b) == doc.to then
        assert(not api.nvim_buf_is_loaded(b) and not vim.bo[b].buflisted, "Destination buffer exists")
      end
    end
  end
end

local function move(client, doc, from, to)
  -- A same-filesystem link fails atomically if the destination now exists.
  vim.fn.mkdir(vim.fs.dirname(to), "p")
  assert(uv.fs_link(from, to))
  local ok, err = uv.fs_unlink(from)
  if not ok then
    uv.fs_unlink(to)
    error(err)
  end
  local attached = vim.lsp.buf_is_attached(doc.buf, client)
  if attached then vim.lsp.buf_detach_client(doc.buf, client) end
  local renamed, reason = pcall(api.nvim_buf_set_name, doc.buf, to)
  if not renamed then
    assert(uv.fs_link(to, from))
    assert(uv.fs_unlink(to))
  end
  if attached then vim.lsp.buf_attach_client(doc.buf, client) end
  assert(renamed, reason)
end

local function commit(client, docs, reverse, finish)
  assert(vim.lsp.get_client_by_id(client), "Language server stopped")
  for _, doc in ipairs(docs) do validate(doc) end
  local done = {}
  local ok, err = pcall(function()
    for _, doc in ipairs(docs) do
      validate(doc)
      if doc.from ~= doc.to then move(client, doc, doc.from, doc.to) end
      table.insert(done, doc)
      if doc.edits then
        if reverse then
          api.nvim_buf_set_lines(doc.buf, 0, -1, false, doc.after)
          vim.bo[doc.buf].modified = doc.modified
        else
          vim.lsp.util.apply_text_edits(doc.edits, doc.buf, "utf-16")
        end
        assert(vim.deep_equal(lines(doc.buf), doc.after), "Unexpected edit result")
      end
    end
    if finish then finish() end
  end)
  if not ok then
    for i = #done, 1, -1 do
      local doc = done[i]
      if doc.from ~= doc.to then move(client, doc, doc.to, doc.from) end
      api.nvim_buf_set_lines(doc.buf, 0, -1, false, doc.before)
      vim.bo[doc.buf].modified = reverse or doc.modified
    end
    error(err)
  end
  for _, doc in ipairs(docs) do
    doc.before, doc.after = doc.after, doc.before
    doc.from, doc.to = doc.to, doc.from
    capture(doc)
  end
  if not reverse and not finish then undo[client] = function() commit(client, docs, true) end end
end

-- Neovim releases differ in CreateFile behavior, including the handling of
-- overwrite=false. Only publish an entire new, same-directory Java source.
local function create(client, ops, origin)
  local path = vim.uri_to_fname(ops[1].uri)
  local change, companion = ops[2], ops[3]
  assert((#ops == 2 or #ops == 3 and companion.textDocument.uri == origin.uri)
    and change.textDocument.uri == ops[1].uri and #change.edits == 1
    and path:match("%.java$") and vim.fs.dirname(path) == vim.fs.dirname(vim.uri_to_fname(origin.uri)),
    "Unsupported file creation")
  local source = change.edits[1].newText
  local output = { "Create file [a]   Cancel [q]   Undo [:JavaLspUndo]", "", "--- /dev/null",
    "+++ " .. vim.fn.fnamemodify(path, ":~:.") }
  for _, line in ipairs(vim.split(source:gsub("\r\n", "\n"):gsub("\n$", ""), "\n", { plain = true })) do
    table.insert(output, "+" .. line)
  end
  local docs, diff = {}
  if companion then
    docs, diff = plan({ documentChanges = { companion } })
    vim.list_extend(output, diff, 2)
  end
  local function available()
    assert(not uv.fs_lstat(path), "Destination already exists")
    for _, b in ipairs(api.nvim_list_bufs()) do
      assert(api.nvim_buf_get_name(b) ~= path, "Destination buffer exists")
    end
  end
  available()
  local buf, disk, tick
  local function publish()
    available()
    local fd, tmp = uv.fs_mkstemp(vim.fs.dirname(path) .. "/.java-lsp-XXXXXX")
    assert(fd, tmp)
    local bytes, reason = uv.fs_write(fd, source, 0)
    local saved = uv.fs_fstat(fd)
    uv.fs_close(fd)
    local ok, err
    if bytes == #source and saved then ok, err = uv.fs_link(tmp, path) end
    uv.fs_unlink(tmp)
    assert(ok, err or reason or "Could not write complete source")
    disk = stamp(path)
    assert(disk and disk[2] == saved.dev and disk[3] == saved.ino, "Destination changed")
    ok, err = pcall(function()
      buf = vim.fn.bufadd(path)
      vim.fn.bufload(buf)
      assert(api.nvim_buf_is_loaded(buf), "Could not open the new file")
      vim.bo[buf].buflisted = true
      if vim.bo[buf].filetype == "" then vim.bo[buf].filetype = "java" end
      tick = api.nvim_buf_get_changedtick(buf)
    end)
    if not ok then
      if vim.deep_equal(disk, stamp(path)) then uv.fs_unlink(path) end
      error(err)
    end
  end
  local function unchanged()
    assert(api.nvim_buf_is_loaded(buf) and api.nvim_buf_get_name(buf) == path
      and not vim.bo[buf].modified and api.nvim_buf_get_changedtick(buf) == tick
      and vim.deep_equal(disk, stamp(path)), "Created file changed, cannot undo")
  end
  local function revert()
    unchanged()
    commit(client, docs, true, function()
      unchanged()
      assert(uv.fs_unlink(path))
    end)
    -- In 0.10 a pending semantic-token reply can outlive a wiped buffer.
    if vim.fn.has("nvim-0.11") == 0 then vim.lsp.semantic_tokens.stop(buf, client) end
    api.nvim_buf_delete(buf, {})
  end
  return function()
    available()
    commit(client, docs, false, publish)
    undo[client] = revert
    return buf
  end, output
end

function M.undo(client)
  local revert = assert(undo[client], "No refactoring to undo")
  revert()
  undo[client] = nil
end

function M.clear(client) undo[client] = nil end

function M.preview(client, edit, origin)
  local function current()
    assert(vim.lsp.get_client_by_id(client), "Language server stopped")
    if origin then
      local buf = vim.uri_to_bufnr(origin.uri)
      assert(vim.lsp.buf_is_attached(buf, client) and vim.lsp.util.buf_versions[buf] == origin.version,
        "Document changed, request a new preview")
    end
  end
  local ops = edit.documentChanges
  if not origin and ops and ops[1] and ops[1].kind == "create" and ops[3] then
    origin = ops[3].textDocument
  end
  current()
  local apply, output
  if ops and ops[1] and ops[1].kind == "create" then
    apply, output = create(client, ops, origin)
  else
    local docs, diff = plan(edit)
    apply, output = function() commit(client, docs) end, diff
  end
  local buf = api.nvim_create_buf(false, true)
  vim.bo[buf].bufhidden = "wipe"
  vim.bo[buf].filetype = "diff"
  api.nvim_buf_set_lines(buf, 0, -1, false, output)
  vim.bo[buf].modifiable = false
  vim.cmd("botright 14split")
  api.nvim_win_set_buf(0, buf)
  local function close() api.nvim_buf_delete(buf, { force = true }) end
  vim.keymap.set("n", "q", close, { buffer = buf, desc = "Cancel refactoring" })
  vim.keymap.set("n", "a", function()
    local ok, result = pcall(function() current() return apply() end)
    if not ok then
      vim.notify(tostring(result), vim.log.levels.ERROR)
    elseif result then
      api.nvim_win_set_buf(0, result)
    else
      close()
    end
  end, { buffer = buf, desc = "Apply refactoring" })
  return buf
end

return M
