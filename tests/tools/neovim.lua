-- Run from the repository root with nvim --headless -i NONE -u NONE -l tests/tools/neovim.lua
vim.opt.runtimepath:prepend(vim.fn.getcwd() .. "/editors/neovim")
vim.opt.hidden = true
local plugin, api = require("java_lsp"), vim.api
local root = vim.fn.tempname() .. " project [A] @ café+"
vim.fn.mkdir(root .. "/.git", "p")
root = vim.uv.fs_realpath(root)
local opts = { executable = vim.env.JAVA_LSP or vim.fn.getcwd() .. "/target/release/java-lsp" }
plugin.setup(opts)
local progress = {}
api.nvim_create_autocmd("LspProgress", { callback = function(event)
  local value = event.data.params.value
  if type(value) == "table" and value.kind then progress[value.kind] = true end
end })
local errors = {}
local notify = vim.notify
vim.notify = function(msg, level, ...)
  if level == vim.log.levels.ERROR then
    table.insert(errors, msg)
  else
    notify(msg, level, ...)
  end
end
local function until_done(check)
  assert(vim.wait(10000, function() return #errors > 0 or check() end, 10), "Timeout")
  assert(not errors[1], errors[1])
end
local function invoke(c, name, ...)
  if vim.fn.has("nvim-0.11") == 1 then return c[name](c, ...) end
  return c[name](...)
end
local function query(c, name, params, buf)
  local r = assert(invoke(c, "request_sync", name, params, 10000, buf))
  assert(not r.err, vim.inspect(r.err))
  return r.result
end
local function content(buf)
  return table.concat(api.nvim_buf_get_lines(buf, 0, -1, false), "\n")
end
local function cursor(buf, name)
  api.nvim_set_current_buf(buf)
  local line = content(buf):find(name, 1, true)
  assert(line, content(buf))
  local prefix = content(buf):sub(1, line - 1)
  local _, n = prefix:gsub("\n", "")
  api.nvim_win_set_cursor(0, { n+1, #prefix:match("[^\n]*$") })
end
local function open(name, ft, text, saved)
  local buf = api.nvim_create_buf(true, false)
  local path = root .. "/" .. name
  vim.fn.mkdir(vim.fs.dirname(path), "p")
  if saved then vim.fn.writefile({ saved }, path) end
  api.nvim_buf_set_name(buf, path)
  api.nvim_buf_set_lines(buf, 0, -1, false, vim.split(text, "\n", { plain = true }))
  vim.bo[buf].filetype = ft
  return buf
end
local function preview(command)
  vim.cmd(command)
  until_done(function() return vim.bo.filetype == "diff" end)
  return content(0)
end
local function press(key) api.nvim_feedkeys(key, "x", false) end
local function includes(buf, word)
  assert(content(buf):find(word, 1, true), content(buf))
end
local function stop(c)
  -- Detach documents first so pending refreshes cannot race shutdown.
  for _, buf in ipairs(vim.tbl_keys(c.attached_buffers)) do
    vim.lsp.buf_detach_client(buf, c.id)
  end
  until_done(function() return not next(c.requests) end)
  invoke(c, "stop")
  until_done(function() return vim.lsp.get_client_by_id(c.id) == nil end)
end
local function ready(buf)
  until_done(function() return vim.lsp.get_clients({bufnr = buf})[1] end)
  local c = vim.lsp.get_clients({bufnr = buf})[1]
  until_done(function() return c.initialized and plugin.status(buf):match("Indexed") end)
  return c
end
local function settings()
  local checkout = root .. "/unmanaged"
  vim.fn.mkdir(checkout .. "/.vscode", "p")
  vim.fn.writefile({ "{ // shared project",
    '  "java.project.sourcePaths": ["code", "api"],',
    '  "java.configuration.runtimes": [{"name": "JavaSE-11", "default": true}],',
    "}" }, checkout .. "/.vscode/settings.json")
  vim.fn.mkdir(checkout .. "/api", "p")
  local helper = checkout .. "/api/Helper.java"
  vim.fn.writefile({ "class Helper { int size; }" }, helper)
  local buf = open("unmanaged/code/App.java", "java", "class App { Helper h; int n = h.size; }")
  local c = ready(buf)
  assert(c.config.root_dir == checkout, c.config.root_dir)
  cursor(buf, "size")
  local params = vim.lsp.util.make_position_params(0, "utf-16")
  local model = query(c, "javaLsp/projectModel", params, buf)
  assert(model.release == 11 and #model.sourceRoots == 2, vim.inspect(model))
  local loc = query(c, "textDocument/definition", params, buf)
  assert(vim.uri_to_fname(loc.uri) == helper, vim.inspect(loc))
  local api_buf = open("unmanaged/api/Helper.java", "java", "class Helper { int count; }")
  assert(ready(api_buf).id == c.id)
  api.nvim_buf_set_lines(buf, 0, -1, false, {"class App { Helper h; int n = h.count; }"})
  cursor(buf, "count")
  loc = query(c, "textDocument/definition", vim.lsp.util.make_position_params(0, "utf-16"), buf)
  assert(vim.uri_to_fname(loc.uri) == helper and loc.range.start.character == 19, vim.inspect(loc))
  stop(c)
  print("VS Code Java source roots, release and unsaved dependency passed")
end

local function eclipse()
  local checkout = root .. "/eclipse"
  vim.fn.mkdir(checkout .. "/.metadata", "p")
  for folder, name in pairs({ client = "Consumer", library = "SDK" }) do
    local dir = checkout .. "/" .. folder
    vim.fn.mkdir(dir, "p")
    vim.fn.writefile({ "<projectDescription><name>" .. name .. "</name></projectDescription>" }, dir .. "/.project")
    local edge = name == "Consumer" and '<classpathentry kind="src" path="/SDK"/>' or ""
    vim.fn.writefile({ '<classpath><classpathentry kind="src" path="code"/>' .. edge .. '</classpath>' }, dir .. "/.classpath")
  end
  local buf = open("eclipse/client/code/C.java", "java", "class C { int n = new p.Api().count(); }")
  local c = ready(buf)
  assert(c.config.root_dir == checkout, c.config.root_dir)
  local sdk = open("eclipse/library/code/p/Api.java", "java", "package p; public class Api { public int count(){return 1;} }")
  assert(ready(sdk).id == c.id)
  cursor(buf, "count")
  local params = vim.lsp.util.make_position_params(0, "utf-16")
  local model = query(c, "javaLsp/projectModel", params, buf)
  assert(model.build == "Eclipse" and model.target == "Consumer#main" and model.dependencyTarget == "SDK#main", vim.inspect(model))
  local loc = query(c, "textDocument/definition", params, buf)
  assert(vim.uri_to_fname(loc.uri) == api.nvim_buf_get_name(sdk), vim.inspect(loc))
  stop(c)
  vim.fn.delete(checkout .. "/.metadata", "d")
  assert(plugin.root(buf) == root)
  print("Eclipse shared workspace and live cross-project definition passed")
end

local function directory_link()
  local checkout = root .. "/physical"
  vim.fn.mkdir(checkout .. "/.git", "p")
  -- Neovim resolves the buffer path. A workspace supplied by the editor
  -- can still use the directory symlink.
  opts.root_dir = root .. "/alias"
  assert(vim.uv.fs_symlink(checkout, opts.root_dir))
  local disk = "public class Service { public int old() {return 1;} }"
  local live = "public class Service { public int sum() {return 2;} }"
  local source = open("alias/Service.java", "java", live, disk)
  local c = ready(source)
  assert(c.config.root_dir == opts.root_dir, c.config.root_dir)
  local caller = open("physical/Client.java", "java", "class Client { int n = new Service().sum(); }")
  assert(ready(caller).id == c.id)
  local function definition(path)
    cursor(caller, "sum")
    local loc = query(c, "textDocument/definition", vim.lsp.util.make_position_params(0, "utf-16"), caller)
    assert(vim.uri_to_fname(loc.uri) == path and api.nvim_buf_get_name(source) == path, vim.inspect(loc))
  end
  local path = checkout .. "/Service.java"
  definition(path)
  local model = query(c, "javaLsp/projectModel", vim.lsp.util.make_position_params(0, "utf-16"), caller)
  assert(vim.uri_to_fname(model.localRoot) == opts.root_dir .. "/", vim.inspect(model))
  cursor(source, "Service")
  preview("JavaLspRename Provider")
  press("a")
  local renamed = checkout .. "/Provider.java"
  until_done(function() return api.nvim_buf_get_name(source) == renamed end)
  includes(caller, "new Provider().sum()")
  assert(vim.fn.readfile(renamed)[1] == disk and not vim.uv.fs_stat(path))
  definition(renamed)
  cursor(source, "Provider")
  vim.cmd("JavaLspUndo")
  until_done(function() return api.nvim_buf_get_name(source) == path end)
  assert(content(source) == live)
  includes(caller, "new Service().sum()")
  definition(path)
  stop(c)
  opts.root_dir = nil
  print("Symlinked project, live definition, class rename and undo passed")
end

local function trust()
  local wrapper = root .. "/build/gradlew"
  vim.fn.mkdir(root .. "/build", "p")
  vim.fn.writefile({ "" }, root .. "/build/settings.gradle")
  vim.fn.writefile({ "#!/bin/sh", "touch executed", "exit 1" }, wrapper)
  assert(vim.fn.setfperm(wrapper, "rwx------") == 1)
  local prompts, confirm = 0, vim.fn.confirm
  vim.fn.confirm = function(message, _, default)
    assert(message:match("Trust") and default == 1)
    prompts = prompts + 1
    return 1
  end
  local buf = open("build/src/main/java/App.java", "java", "class App {}")
  local c = ready(buf)
  until_done(function() return prompts == 1 end)
  assert(prompts == 1 and not vim.uv.fs_stat(root .. "/build/executed"))
  cursor(buf, "App")
  vim.cmd("JavaLspTrust")
  until_done(function() return plugin.status(buf):match("Build import failed") end)
  assert(prompts == 1 and vim.uv.fs_stat(root .. "/build/executed"))
  includes(buf, "class App")
  vim.fn.confirm = confirm
  stop(c)
  print("Safe trust prompt, explicit import, progress and fallback passed")
end

local function spark()
  local file = "target/matrix/spark-4.0.0-2.13/classpath"
  if not vim.uv.fs_stat(file) then return end
  vim.fn.mkdir(root .. "/spark/.git", "p")
  opts.init_options = { classpath = vim.split(vim.fn.readfile(file)[1], ":", { plain = true }) }
  local buf = open("spark/Job.java", "java",
    'import org.apache.spark.sql.SparkSession;\nclass Job { SparkSession run(){ return SparkSession.builder().appName("demo").getOrCreate(); } }')
  local c = ready(buf)
  cursor(buf, "appName")
  local function explain(cmd, expected)
    vim.cmd("JavaLspExplain" .. cmd)
    local found
    until_done(function()
      for _, win in ipairs(api.nvim_list_wins()) do
        if api.nvim_win_get_config(win).relative ~= "" then
          local text = content(api.nvim_win_get_buf(win))
          if text:find(expected, 1, true) then found = win; return true end
        end
      end
    end)
    api.nvim_win_close(found, true)
  end
  explain("", "spark-sql-api_2.13-4.0.0.jar")
  explain(" java.lang.String", "java.base")
  explain(" example.Missing", "No matching class")
  local params = vim.lsp.util.make_position_params(0, "utf-16")
  local result = query(c, "textDocument/completion", params, buf)
  assert(c.server_capabilities.completionProvider.resolveProvider)
  local item = assert(vim.iter(result.items):find(function(row) return row.label == "appName" end))
  local selected = query(c, "completionItem/resolve", item, buf)
  assert(selected.documentation.value:find("name for the application", 1, true), vim.inspect(selected))
  assert(selected.detail == item.detail)
  local hover = query(c, "textDocument/hover", params, buf)
  assert(hover.contents.value:find("name for the application", 1, true), vim.inspect(hover))
  local loc = query(c, "textDocument/definition", params, buf)
  loc = loc[1] or loc
  assert(loc.uri and loc.uri:match("%.scala$"), vim.inspect(loc))
  assert(vim.lsp.util.show_document(loc, "utf-16", { focus = true }))
  assert(api.nvim_get_current_line():match("def appName"), api.nvim_get_current_line())
  assert(vim.bo.readonly and not vim.bo.modifiable and not vim.bo.swapfile)
  local library = api.nvim_get_current_buf()
  assert(vim.lsp.buf_is_attached(library, c.id))
  local model = query(c, "javaLsp/projectModel", {
    textDocument = { uri = vim.uri_from_bufnr(library) }, className = "org.apache.spark.sql.SparkSession",
  }, library)
  assert(model.archive:find("spark-sql-api_2.13-4.0.0.jar", 1, true), vim.inspect(model))
  assert(#vim.lsp.get_clients({name = "java-lsp"}) == 1)
  stop(c)
  print("Spark 4 completion and navigation to a read-only Scala source passed")
end

local function repair(c)
  local function choose(buf, word, title)
    cursor(buf, word)
    vim.lsp.buf.code_action({ apply = true, filter = function(action)
      return action.title == title
    end })
    until_done(function() return vim.bo.filetype == "diff" end)
  end

  local source = "package demo; class Usage { Widget make(String text) { return new Widget(text); } }"
  local buf = open("demo/Usage.java", "java", source)
  local path = root .. "/demo/Widget.java"
  local function propose()
    choose(buf, "Widget", "Create class 'Widget'")
    includes(0, "+public class Widget")
    includes(0, "+    public Widget(String text)")
    assert(not vim.uv.fs_lstat(path))
  end
  propose()
  press("q")
  assert(not vim.uv.fs_lstat(path))

  propose()
  api.nvim_buf_set_lines(buf, 0, 0, false, { "// changed" })
  press("a")
  assert(table.remove(errors):find("changed"))
  assert(not vim.uv.fs_lstat(path))
  press("q")

  propose()
  vim.fn.writefile({ "// arrived meanwhile" }, path)
  press("a")
  assert(table.remove(errors):find("exists"))
  assert(vim.fn.readfile(path)[1] == "// arrived meanwhile")
  press("q")
  vim.fn.delete(path)

  propose()
  press("a")
  assert(not errors[1], errors[1])
  until_done(function() return vim.bo.filetype == "java" and vim.lsp.buf_is_attached(0, c.id) end)
  assert(api.nvim_buf_get_name(0) == path)
  assert(vim.fn.readfile(path)[1] == "package demo;")
  includes(0, "public Widget(String text)")
  cursor(buf, "Widget")
  local loc = query(c, "textDocument/definition", vim.lsp.util.make_position_params(0, "utf-16"), buf)
  loc = loc[1] or loc
  assert(vim.uri_to_fname(loc.uri) == path, vim.inspect(loc))
  vim.cmd("JavaLspUndo")
  assert(not vim.uv.fs_lstat(path))
  assert(not errors[1], errors[1])
  print("Java create-type action, preview, stale document, no overwrite, definition and undo passed")
  local casts = [[package demo;
class Casts {
    int length(Object o) {
        if (!(o instanceof String)) return 0;
        final String shortText = (String) o;
        return shortText.length();
    }
}]]
  local cast = open("demo/Casts.java", "java", casts)
  ready(cast)
  local function propose_pattern()
    choose(cast, "shortText =", "Replace cast with pattern variable")
    includes(0, "instanceof final String shortText")
    includes(0, "-        final String shortText = (String) o;")
  end
  propose_pattern()
  press("q")
  assert(content(cast) == casts)
  propose_pattern()
  press("a")
  includes(cast,"instanceof final String shortText")
  cursor(cast, "shortText.length")
  local binding = query(c, "textDocument/definition", vim.lsp.util.make_position_params(0, "utf-16"), cast)
  assert(binding.range.start.line == 3, vim.inspect(binding))
  vim.cmd("JavaLspUndo")
  assert(content(cast) == casts)
  print("Pattern variable preview, cancellation, navigation and undo passed")

  local loops = [[package demo;
class Lengths {
    int total(String[] words) {
        int n = 0;
        for (int i = 0; i < words.length; i++) {
            final String word = words[i];
            n += word.length();
        }
        return n;
    }
}]]
  local lengths = open("demo/Lengths.java", "java", loops)
  ready(lengths)
  for _, key in ipairs({ "q", "a" }) do
    choose(lengths, "for (", "Replace with enhanced for loop")
    includes(0, "for (final String word : words)")
    includes(0, "-            final String word = words[i];")
    press(key)
    if key == "a" then
      cursor(lengths, "word.length")
      local decl = query(c, "textDocument/definition", vim.lsp.util.make_position_params(0, "utf-16"), lengths)
      assert(decl.range.start.line == 4, vim.inspect(decl))
      vim.cmd("JavaLspUndo")
    end
    assert(content(lengths) == loops)
  end
  print("Enhanced for loop preview, cancellation, navigation and undo passed")

  local wrappers = [[package demo;
class Wrappers {
    Integer boxed(int i) { return Integer.valueOf(i); }
    int number(Integer i) { return i.intValue(); }
    int first(java.util.List<Integer> a) { return a.isEmpty() ? -1 : a.get(0); }
}]]
  local wrapped = open("demo/Wrappers.java", "java", wrappers)
  ready(wrapped)
  local conversions = {
    { "valueOf", "Remove explicit boxing", "Integer boxed(int i) { return i; }" },
    { "intValue", "Remove explicit unboxing", "int number(Integer i) { return i; }" },
  }
  local model = query(c, "javaLsp/projectModel", { textDocument = { uri = vim.uri_from_bufnr(wrapped) } }, wrapped)
  if model.release >= 21 then
    table.insert(conversions, { "get(0)", "Use getFirst()", "return a.isEmpty() ? -1 : a.getFirst();" })
  end
  for _, case in ipairs(conversions) do
    cursor(wrapped, case[1])
    -- Separate fixture setup from the next interactive undo block.
    vim.cmd("let &g:undolevels = &g:undolevels")
    vim.lsp.buf.code_action({ apply = true, filter = function(action)
      return action.title == case[2] and action.isPreferred
    end })
    until_done(function() return content(wrapped):find(case[3], 1, true) end)
    vim.cmd("silent undo")
    assert(content(wrapped) == wrappers, content(wrapped))
  end
  print("Primitive conversion and collection quick fixes with undo passed")

  local original = "package demo; class Area { static int cost(int n){ /* 😀 */ return n * n + 1; } }"
  local caller = "package demo; class Shop { int quote(int units){ return Area.cost(units); } }"
  local area = open("demo/Area.java", "java", original)
  local shop = open("demo/Shop.java", "java", caller)
  ready(shop)
  for _, key in ipairs({ "q", "a" }) do
    cursor(area, "n * n")
    vim.cmd("normal! v4l\027")
    local diff = preview("'<,'>JavaLspExtract parameter total")
    for _, word in ipairs({ "int total", "return total + 1", "cost(units, units * units)" }) do
      assert(diff:find(word, 1, true), diff)
    end
    press(key)
    if key == "a" then
      includes(area, "int n, int total")
      includes(shop, "Area.cost(units, units * units)")
      vim.cmd("JavaLspUndo")
    end
    assert(content(area) == original and content(shop) == caller)
  end
  cursor(area, "n * n")
  vim.cmd("normal! v4l\027")
  local forwarded = preview("'<,'>JavaLspExtract! parameter total")
  assert(forwarded:find("return cost(n, n * n);", 1, true) and not forwarded:find("Shop.java", 1, true), forwarded)
  press("a")
  includes(area, "int n, int total")
  includes(area, "return cost(n, n * n);")
  includes(area, "return total + 1")
  assert(content(shop) == caller)
  vim.cmd("JavaLspUndo")
  assert(content(area) == original and content(shop) == caller)
  print("Visual parameter extraction, forwarding overload, cross-file preview, cancellation and undo passed")

  local profile = [[package demo;
class Profile implements java.io.Serializable {
    private static final long serialVersionUID = 1L;
}]]
  local serial = open("demo/Profile.java", "java", profile)
  ready(serial)
  for _, key in ipairs({ "q", "a" }) do
    choose(serial, "serialVersionUID", "Annotate with @Serial")
    includes(0, "+import java.io.Serial;")
    includes(0, "+    @Serial")
    press(key)
    if key == "a" then
      includes(serial, "import java.io.Serial;")
      includes(serial, "\n    @Serial\n    private static final long")
      vim.cmd("JavaLspUndo")
    end
    assert(content(serial) == profile)
  end
  print("Serialization annotation and import preview, cancellation, apply and undo passed")

  local declaration = "module jdbc.client {\n    // keep this comment\n}"
  local usage = "package jdbc;\nclass Pool { Connection connection; }"
  local descriptor = open("jdbc/module-info.java", "java", declaration)
  local pool = open("jdbc/jdbc/Pool.java", "java", usage)
  assert(ready(descriptor).id == c.id and ready(pool).id == c.id)
  local function propose_module()
    choose(pool, "Connection", "Add 'requires java.sql' to module 'jdbc.client' and import java.sql.Connection")
    includes(0,"requires java.sql;")
    includes(0,"import java.sql.Connection;")
  end
  propose_module()
  press("q")
  assert(content(pool) == usage and content(descriptor) == declaration)
  propose_module()
  press("a")
  includes(descriptor,"// keep this comment\n    requires java.sql;")
  includes(pool,"import java.sql.Connection;")
  cursor(pool, "Connection connection")
  local connection = query(c, "textDocument/definition", vim.lsp.util.make_position_params(0, "utf-16"), pool)
  assert(vim.uri_to_fname(connection.uri):match("/Connection.java$"), vim.inspect(connection))
  vim.cmd("JavaLspUndo")
  assert(content(pool) == usage and content(descriptor) == declaration)
  print("Java module and import preview, cancellation, navigation and undo passed")
  local rewrites = [[package demo;
import java.util.function.Function;
class Pipeline {
    Function<String,Integer> parse() { return s -> Integer.parseInt(s); }
    Function<String,String> trim() { return String::trim; }
}]]
  local pipeline = open("demo/Pipeline.java", "java", rewrites)
  ready(pipeline)
  for _, case in ipairs({
    { "->", "Replace lambda with method reference", "Integer::parseInt" },
    { "::", "Replace method reference with lambda", "receiver -> receiver.trim()" },
  }) do
    choose(pipeline,case[1],case[2])
    includes(0,case[3])
    press("q")
    assert(content(pipeline)==rewrites)
    choose(pipeline,case[1],case[2])
    press("a")
    includes(pipeline,case[3])
    api.nvim_set_current_buf(pipeline)
    vim.cmd("JavaLspUndo")
    assert(content(pipeline)==rewrites and not errors[1], errors[1] or content(pipeline))
  end
  print("Callable conversion preview, cancellation, apply and undo passed")
  local raw = [[// café 😀
package demo;

import java.util.Set;
import java.util.Optional;
import java.util.List;
import java.util.Map;
import java.util.Date;
import java.time.Instant;

class Imports {
    Map<String,List<Optional<Date>>> m;
    Set<Integer> values;
}]]
  local file = open("demo/Imports.java", "java", raw)
  ready(file)
  vim.bo[file].fileformat = "dos"
  local function check_imports(command, before, expected)
    cursor(file, "class Imports")
    local diff = preview(command)
    assert(diff:find("+import ", 1, true), diff)
    press("q")
    assert(content(file) == before)
    cursor(file, "class Imports")
    preview(command)
    press("a")
    assert(content(file) == expected, content(file))
    assert(vim.bo[file].fileformat == "dos")
    api.nvim_set_current_buf(file)
    vim.cmd("JavaLspUndo")
    assert(content(file) == before and not errors[1], errors[1] or content(file))
  end
  check_imports("JavaLspOrganizeImports", raw, raw:gsub("import .-Instant;", "import java.util.*;"))
  local missing = [[package demo;

import java.io.File;
import java.util.Set;

class Imports { Set<File> files; ArrayList<File> values; }]]
  api.nvim_buf_set_lines(file, 0, -1, false, vim.split(missing, "\n", { plain = true }))
  check_imports("JavaLspAddMissingImports", missing, missing:gsub("import java.util.Set;", "import java.util.ArrayList;\nimport java.util.Set;"))
  print("Java imports preview, cancellation, apply and undo passed")
  local original = [[package demo;
class Wrapper {
    private final java.util.List<String> values = new java.util.ArrayList<>();
    private int twice(int n) { return n + n; }
    int test(int i) { return twice(i++); }
}]]
  local wrapper = open("demo/Wrapper.java", "java", original)
  ready(wrapper)
  for _, case in ipairs({
    { "Wrapper", "JavaLspGenerate delegate values add(String) size", "return this.values.add(" },
    { "Wrapper", "JavaLspGenerate override toString", "return super.toString();" },
    { "Wrapper", "JavaLspGenerate getters values", "return this.values;" },
    { "twice(int", "JavaLspInline", "int n = i++;" },
  }) do
    cursor(wrapper, case[1])
    local text = preview(case[2])
    assert(text:find(case[3], 1, true) and not text:find("void add(", 1, true), text)
    press("a")
    includes(wrapper, case[3])
    api.nvim_set_current_buf(wrapper)
    vim.cmd("JavaLspUndo")
    assert(content(wrapper) == original and not errors[1], errors[1] or content(wrapper))
  end
  print("Overload-specific delegate generation, override, getter, inline preview and undo passed")
  local contract = [[package demo;
import java.util.List;
public class Names<T> {
    public List<T> values(T item) { return List.of(item); }
    public void reset() {}
}]]
  local src = open("demo/Names.java", "java", contract)
  local api_path = root .. "/demo/Lookup.java"
  ready(src)
  cursor(src, "Names")
  local function extract()
    local text = preview("JavaLspExtractInterface Lookup values")
    includes(0, "+public interface Lookup<T>")
    includes(0, "+    List<T> values(T item);")
    includes(0, "+public class Names<T> implements Lookup<T>")
    assert(not text:find("+    void reset", 1, true))
    assert(not vim.uv.fs_lstat(api_path))
  end
  extract()
  press("q")
  assert(content(src) == contract and not vim.uv.fs_lstat(api_path))
  cursor(src, "Names")
  extract()
  vim.fn.writefile({ "// other writer" }, api_path)
  press("a")
  assert(table.remove(errors):find("exists"))
  assert(content(src) == contract and vim.fn.readfile(api_path)[1] == "// other writer")
  press("q")
  vim.fn.delete(api_path)
  cursor(src, "Names")
  extract()
  press("a")
  assert(not errors[1], errors[1])
  until_done(function() return vim.bo.filetype == "java" and vim.lsp.buf_is_attached(0, c.id) end)
  assert(api.nvim_buf_get_name(0) == api_path)
  includes(0, "public interface Lookup<T>")
  includes(src, "implements Lookup<T>")
  includes(src, "@Override")
  cursor(src, "Lookup")
  loc = query(c, "textDocument/definition", vim.lsp.util.make_position_params(0, "utf-16"), src)
  loc = loc[1] or loc
  assert(vim.uri_to_fname(loc.uri) == api_path, vim.inspect(loc))
  vim.cmd("JavaLspUndo")
  assert(content(src) == contract and not vim.uv.fs_lstat(api_path))
  assert(not errors[1], errors[1])
  cursor(src, "values")
  choose(src, "values", "Extract interface")
  press("a")
  until_done(function() return vim.bo.filetype == "java" and vim.lsp.buf_is_attached(0, c.id) end)
  includes(0, "interface NamesInterface<T>")
  includes(src, "implements NamesInterface<T>")
  api.nvim_buf_set_lines(src, 0, 0, false, { "// changed" })
  vim.cmd("JavaLspUndo")
  assert(table.remove(errors):find("changed"))
  assert(vim.uv.fs_lstat(root .. "/demo/NamesInterface.java"))
  includes(src, "// changed")
  print("Extract interface, combined preview, race refusal, navigation and grouped undo passed")
  local other = open("demo/More.java", "java", "package demo; class More { NewOtherModel obj; }")
  choose(other, "NewOtherModel", "Create class 'NewOtherModel'")
  press("a")
  local new = api.nvim_get_current_buf()
  assert(api.nvim_buf_get_name(new) == root .. "/demo/NewOtherModel.java")
  api.nvim_buf_set_lines(new, -1, -1, false, { "// new work" })
  cursor(other, "NewOtherModel")
  vim.cmd("JavaLspUndo")
  assert(table.remove(errors):find("changed"))
  assert(vim.uv.fs_lstat(root .. "/demo/NewOtherModel.java"))
  includes(new, "// new work")

  local code = "package demo; class Calc { int add(int left) { return left + extra; } }"
  local caller = "package demo; class Caller { int test(Calc c){ return c.add(3); } }"
  local calc = open("demo/Calc.java", "java", code)
  local user = open("demo/Caller.java", "java", caller)
  choose(calc, "extra", "Create parameter 'extra'")
  includes(0, "Calc.java")
  includes(0, "Caller.java")
  press("a")
  includes(calc, "int left, int extra")
  includes(user, "c.add(3, 0)")
  cursor(calc, "add")
  vim.cmd("JavaLspUndo")
  assert(content(calc) == code and content(user) == caller)
  print("Edited new file retained, multi-file parameter fix and grouped undo passed")
end

local function main()
  local original = "class Person { public String getName() {return null;} }"
  local j = open("java/Person.java", "java", original)
  local k = open("kotlin/Use.kt", "kotlin", "fun use(p: Person) = p.name")
  local s = open("scala/Use.scala", "scala", "object Use { def text(p: Person) = p.getName() }")
  local c = ready(j)
  assert(c.config.root_dir == root, c.config.root_dir)
  until_done(function() return progress.begin and progress["end"] end)
  assert(vim.lsp.buf_is_attached(k, c.id) and vim.lsp.buf_is_attached(s, c.id))
  cursor(j, "getName")
  local diff = preview("JavaLspRename getDisplayName")
  for _, name in ipairs({ "Person.java", "Use.kt", "Use.scala", "p.displayName", "p.getDisplayName()" }) do
    assert(diff:find(name, 1, true), diff)
  end
  assert(content(j) == original)
  press("q")
  assert(content(j) == original)
  cursor(j, "getName")
  preview("JavaLspRename getDisplayName")
  api.nvim_buf_set_lines(k, 0, 0, false, {"// editing"})
  press("a")
  assert(table.remove(errors):find("changed"), vim.inspect(errors))
  assert(content(j) == original)
  press("q")
  cursor(j, "getName")
  preview("JavaLspRename getDisplayName")
  press("a")
  until_done(function() return vim.bo.filetype ~= "diff" end)
  includes(j, "getDisplayName")
  includes(k, "p.displayName")
  includes(s, "p.getDisplayName()")
  cursor(j, "getDisplayName")
  vim.cmd("JavaLspUndo")
  assert(content(j) == original)
  includes(k, "p.name")
  includes(k, "// editing")
  includes(s, "p.getName()")
  print("Shared client, preview, cancel, stale versions, mixed-language rename and grouped undo passed")
  local api_text = "package a; public class Api { public int add(int left, int right) {return left+right;} }"
  local a = open("a/Api.java", "java", api_text .. " // unsaved", api_text)
  local use = open("b/User.java", "java", "package b; import a.Api; class User { int use(Api a){return a.add(1,2);} }")
  cursor(a, "add")
  preview("JavaLspChangeSignature [1,0]")
  press("a")
  includes(a, "int right, int left")
  includes(use, "add(2, 1)")
  cursor(a, "add")
  vim.cmd("JavaLspUndo")
  cursor(a, "Api")
  preview("JavaLspMove relocated")
  press("a")
  until_done(function() return vim.bo.filetype ~= "diff" end)
  assert(api.nvim_buf_get_name(a) == root .. "/relocated/Api.java")
  assert(vim.fn.readfile(api.nvim_buf_get_name(a))[1] == api_text)
  includes(a, "// unsaved")
  includes(use, "import relocated.Api")
  cursor(use, "add")
  local loc = query(c, "textDocument/definition", vim.lsp.util.make_position_params(0, "utf-16"), use)
  assert(vim.uri_to_fname(loc.uri) == api.nvim_buf_get_name(a), vim.inspect(loc))
  cursor(a, "Api")
  vim.cmd("JavaLspUndo")
  until_done(function() return api.nvim_buf_get_name(a) == root .. "/a/Api.java" end)
  includes(use, "import a.Api")
  assert(content(a) == api_text .. " // unsaved")
  cursor(use, "add")
  loc = query(c, "textDocument/definition", vim.lsp.util.make_position_params(0, "utf-16"), use)
  assert(vim.uri_to_fname(loc.uri) == api.nvim_buf_get_name(a), vim.inspect(loc))
  print("Change signature, package move, navigation and undo passed")
  repair(c)
  stop(c)
  settings()
  eclipse()
  directory_link()
  trust()
  spark()
end
local ok, err = xpcall(main, debug.traceback)
vim.fn.delete(root, "rf")
assert(ok, err)
