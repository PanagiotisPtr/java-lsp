-- Run with -c 'luafile tests/tools/complete.lua' so insert mode gets a real event loop.
local api = vim.api
vim.opt.runtimepath:prepend(vim.fn.getcwd() .. "/editors/neovim")
vim.opt.completeopt = { "menuone", "noinsert", "noselect" }
vim.opt.showmode = false
vim.opt.shortmess:append("c")
local plugin = require("java_lsp")
local root, buf = vim.fn.tempname(), api.nvim_get_current_buf()
vim.fn.mkdir(root .. "/.git", "p")
local function finish(err)
  vim.fn.delete(root, "rf")
  if err then print(err); vim.cmd("cquit!") end
  vim.cmd("qa!")
end

local function later(fn)
  vim.defer_fn(function()
    local ok, err = xpcall(fn, debug.traceback)
    if not ok then finish(err) end
  end, 15)
end

local cases = {
  -- Initial expression, menu label, expected result, optional keystrokes, import
  { "case TUE|", "TUESDAY", "case TUESDAY", nil, nil, nil,
    "class Demo { void f(java.time.DayOfWeek d){ switch(d) {", unfinished = true },
  { "case TH|ING", "THURSDAY", "case THURSDAY", nil, nil, nil,
    "class Demo { void f(java.time.DayOfWeek d){ switch(d) {", unfinished = true },
  { "@Deprecated(fo|", "forRemoval = true", "@Deprecated(forRemoval = true", nil, nil, nil,
    "class Demo {", unfinished = true },
  { "@Deprecated(fo|", "forRemoval = true", "@Deprecated(fo", "<C-e>", nil, nil,
    "class Demo {", unfinished = true },
  { "return WE|", "WEDNESDAY", "return DayOfWeek.WEDNESDAY", nil, "java.time.DayOfWeek", nil,
    "class Demo { java.time.DayOfWeek f(){", unfinished = true },
  { "String local = te|", "text", "String local = text", nil, nil, nil,
    "class Demo { void f(String text){", unfinished = true },
  { "s.sub|marine(1)", "substring", "s.substring(1)" },
  { "s.sub|marine /* keep */ (1)", "substring", "s.substring /* keep */ (1)" },
  { "s.str|anger", "strip", "s.strip()" },
  { "s.sub|marine", "substring", "s.substring(1)", "1" },
  { "s.sub|", "substring", "s.substring(1)", "1" },
  { "new ArrayLi|ving", "ArrayList", "new ArrayList<>()", nil, "ArrayList" },
  { "new ArrayLi|ving<>(2)", "ArrayList", "new ArrayList<>(2)", nil, "ArrayList" },
  { "new ArrayLi|", "ArrayList", "new ArrayList<>()", nil, "ArrayList" },
  { "new |", "ArrayList", "new ArrayList<>()", nil, "ArrayList", "java.util.List<String>" },
  { "new H|<>(2)", "HashMap", "new HashMap<>(2)", nil, "HashMap", "java.util.Map<String, Long>" },
  { "s::tri|", "trim", "s::trim", nil, nil, "java.util.function.Supplier<String>" },
  { "java.util.Collections.<String>emp|tySet()", "emptyList", "java.util.Collections.<String>emptyList()",
    nil, nil, "java.util.List<String>" },
  { "java.util.Collections::<String>emp|", "emptyList", "java.util.Collections::<String>emptyList",
    nil, nil, "java.util.function.Supplier<java.util.List<String>>" },
  { "java.util.Optional.of(s).map(String::|)", "length", "java.util.Optional.of(s).map(String::length)",
    nil, nil, "java.util.Optional<Integer>", rank = 2 }, -- hashCode is also compatible
  { "String::le|", "length", "String::length", nil, nil, "java.util.function.ToIntFunction<String>" },
  { "String[]::|", "new", "String[]::new", nil, nil, "java.util.function.IntFunction<String[]>" },
  { "s.sub|marine(1)", "substring", "s.submarine(1)", "<C-e>" },
  { "ru|nner", "run", '@Override\n    public void run() {\n        /*task*/ throw new UnsupportedOperationException("run");\n    }',
    "/*task*/ ", nil, nil, "class Demo implements Runnable {" },
  { "toStr|", "toString", "@Override\n    public String toString() {\n        return super.toString();\n    }",
    nil, nil, nil, "class Demo {" },
  { "getSi|", "getSize", "public int getSize() {\n        return this.size;\n    }",
    nil, nil, nil, "class Demo { private int size;" },
  { "public setTit|", "setTitle", "public void setTitle(String title) {\n        this.title = title;\n    }",
    nil, nil, nil, "class Demo { private String title;" },
  { "psv|", "psvm", "public static void main(String[] args) {\n        /* run */\n    }",
    "/* run */", nil, nil, "class Demo {" },
  { "sou|", "sout", 'System.out.println(s);', "s", nil, nil, "class Demo { void run(String s) {", true },
  { "s.trim().sou|", "sout", 'System.out.println(s.trim());', nil, nil, nil, "class Demo { void run(String s) {", true },
  { "ok.if|", "if", "if (ok) {\n        return;\n    }", "return;", nil, nil, "class Demo { void run(boolean ok) {", true },
  { "s.nn|;", "nn", "if (s != null) {\n        return;\n    }", "return;", nil, nil, "class Demo { void run(String s) {", true },
  { "s.trim().va|", "var", "var result = s.trim();", "result", nil, nil, "class Demo { void run(String s) {", true },
  { "values.fo|", "for", "for (var value : values) {\n        \n    }", "value", nil, nil, "class Demo { void run(int[] values) {", true },
  { "s.trim().sou|", "sout", "s.trim().sou", "<C-e>", nil, nil, "class Demo { void run(String s) {", true },
  { "s.isEmpty().no|", "not", "!s.isEmpty()" },
  { "TH|", "THURSDAY", "DayOfWeek.THURSDAY", nil, "java.time.DayOfWeek", "java.time.DayOfWeek" },
  { "FR|OZEN", "FRIDAY", "DayOfWeek.FRIDAY", nil, "java.time.DayOfWeek", "java.time.DayOfWeek" },
  { "FR|OZEN", "FRIDAY", "FROZEN", "<C-e>", nil, "java.time.DayOfWeek" },
  { "case TUESDAY, T|EST -> 1; default -> 0; }; }", "THURSDAY",
    "case TUESDAY, THURSDAY -> 1; default -> 0; }; }", nil, nil, nil,
    "class Demo { int f(java.time.DayOfWeek d) { return switch(d) {" },
  { "@Deprecated(si|n) int x;", "since", '@Deprecated(since = "1.2") int x;',
    "1.2", nil, nil, "class Demo {" },
  { "@Deprecated(f|lag) int x;", "forRemoval = true", "@Deprecated(forRemoval = true) int x;",
    nil, nil, nil, "class Demo {" },
  { "@java.lang.annotation.Retention(RU|N) @interface Check {}", "RUNTIME",
    "@java.lang.annotation.Retention(RetentionPolicy.RUNTIME) @interface Check {}",
    nil, "java.lang.annotation.RetentionPolicy", nil, "class Demo {" },
}

local function test(i)
  if vim.snippet.active() then vim.snippet.stop() end
  if i > #cases then
    print(("Accepted or cancelled %d built-in Java completions"):format(#cases))
    return finish()
  end
  local initial, label, expected, input, import = unpack(cases[i], 1, 5)
  local left = "class Demo { " .. (cases[i][6] or "Object") .. " f(String s) { /* 😀 */ return "
  local right = "; } }"
  local start = initial:find("|", 1, true) - 1
  if cases[i][7] then left, right = cases[i][7] .. "\n    ", "\n}" end
  if cases[i][8] then right = "\n} }" end
  if cases[i].unfinished then right = "" end
  local code = left .. initial:gsub("|", "") .. right
  api.nvim_buf_set_lines(buf, 0, -1, false, vim.split(code, "\n", { plain = true }))
  api.nvim_win_set_cursor(0, { cases[i][7] and 2 or 1, #left:match("[^\n]*$") + start })
  vim.cmd(cases[i][7] and initial:sub(-1) == "|" and "startinsert!" or "startinsert")
  local function verify()
    local result = table.concat(api.nvim_buf_get_lines(buf, 0, -1, false), "\n")
    if import and not import:find(".", 1, true) then import = "java.util." .. import end
    local code = (import and ("import " .. import .. ";\n\n") or "") .. left .. expected .. right
    assert(result == code, initial .. " produced\n" .. result .. "\nExpected\n" .. code)
    assert(vim.v.errmsg == "", vim.v.errmsg)
    vim.cmd("stopinsert")
    later(function() test(i + 1) end)
  end
  local function select_item()
    if vim.fn.pumvisible() == 0 then return later(select_item) end
    for index, item in ipairs(vim.fn.complete_info({ "items" }).items) do
      if item.abbr == label then
        if cases[i][6] then assert(index == (cases[i].rank or 1), label .. " ranked " .. index) end
        api.nvim_select_popupmenu_item(index - 1, true, input ~= "<C-e>", {})
        -- On 0.11+ CompleteDone can first request documentation. Wait for
        -- the actual reply instead of guessing when expansion has finished.
        local function accepted()
          for _, client in ipairs(vim.lsp.get_clients({ bufnr = buf })) do
            for _, r in pairs(client.requests) do
              if r.type == "pending" and r.method == "completionItem/resolve" then
                return later(accepted)
              end
            end
          end
          if input then api.nvim_input(input) end
          later(verify)
        end
        later(accepted)
        return
      end
    end
    error("Missing " .. label .. " for " .. initial)
  end
  later(function()
    if vim.lsp.completion then vim.lsp.completion.get() else api.nvim_input("<C-x><C-o>") end
    later(select_item)
  end)
end

local function main()
  api.nvim_buf_set_name(buf, root .. "/Demo.java")
  vim.bo[buf].filetype = "java"
  local id = plugin.start(buf, { executable = vim.env.JAVA_LSP or vim.fn.getcwd() .. "/target/release/java-lsp",
    init_options = { trusted = false, offline = true } })
  assert(vim.wait(10000, function() return plugin.status(buf):match("Indexed") end))
  if vim.lsp.completion then vim.lsp.completion.enable(true, id, buf)
  else vim.bo[buf].omnifunc = "v:lua.vim.lsp.omnifunc" end
  test(1)
end
vim.defer_fn(function() finish("Timed out waiting for completion") end, 20000)
local ok, err = xpcall(main, debug.traceback)
if not ok then finish(err) end
