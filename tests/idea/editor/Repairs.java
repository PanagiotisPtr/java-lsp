package sample;

import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;

final class Repairs {
    private void sendWork(int id) { deliver(id, "hello"); }
    static int process(String input) { return calculate(input, 3); }
    String instance(String value) { return this.format(value); }
    String join(List<String> labels) { String joined = combine(labels); return joined; }
    boolean test(int n) { if (accepts(n)) return true; return false; }
    int sum(int[] values) { return total(values); }
    void assign(int size) { capacity = size; }
    int get() { return count; }
    String read(Path file) { return Files.readString(file); }
    void touch(Path file) { Files.createFile(file); }
    void both(Path file) throws ClassNotFoundException { Files.delete(file); }
    int readSize(Path file) { String line = Files.readString(file); return line.length(); }
    int wrongType() { String value = 5; return value.length(); }
    String convert(int number) { return number; }
    int narrow(long number) { return number; }
    void background(Path file) { Runnable r = () -> Files.delete(file); }
    static class Task implements Runnable {
        public void run() { Files.delete(Path.of("tmp")); }
    }
    void store(String name) throws IOException { throw new IOException(name); }
    void submit(String name) { store(name); }
    void impossible() { try { System.nanoTime(); } catch(IOException e) {} }
    void unusedThrows() throws IOException {}
    void missing() { ArrayList<String> names = new ArrayList<>(); }
    void stringSwitch(String input) { int value = input; }
    boolean compare(int n) { return n = 4; }
    void take(int num) {}
    void give(long n) { take(n); }
    void caller() { Helper.process(12); }
    static class Helper {}
    static final int COUNT = count();
    int multiply(int n) { return n * factor(n); }
    String greet(String text) { return "Hello " + nameOf(text); }
    boolean valid(int a) { return sizeOf(a) > a; }
    Runnable r = () -> runWork();
    java.util.function.Function<String, Integer> handle = v -> convertValue(v);
    int increment(int x) { return x + delta; }
    int assignFromCall() { int i; i = fetch(); return i; }
    String[] names(int[] ids) { return new String[]{lookup(ids[0])}; }
    int index(int[] values) { return values[select()]; }
    boolean correct(String input) { return input != null && check(input); }
    void lambda() { List.of("item").forEach(s -> logItem(s)); }
    List<Integer> map() { return List.of("ab").stream().map(s -> lengthOf(s)).toList(); }
    int methods() { java.util.function.IntUnaryOperator op = this::twice; return op.applyAsInt(2); }
    String typeCast(Object x) { return x; }
    long parse(String text) { return text; }
    int expression(long first, long second) { return first + second; }
    boolean compareText(String name) { return name = "value"; }
    int parseInteger(String s) { return parseInt(s); }
    int maxValue(int x, int y) { return max(x, y); }
    String getEnv(String name) { return getenv(name); }
    String greeting() { return HELLO; }
    Item newItem(String name, long size) { return new Item(name, size); }
    static class Item {}
    void missingType() { Widget widget = new Widget("init"); }
    void unused() { int answer = 42; }
    void badOverride() { }
    String unchecked(Object arg) { String value = arg; return value; }
    int required(boolean b) { if (b) return 1; }
    Object value(boolean ok) { if (ok) return "a"; }
    int throwError() { throw new IOException("missing"); }
    int handle(Path p) { try { return (int) Files.size(p); } catch (IllegalStateException e) { return -1; } }
    Runnable background = () -> { Files.delete(Path.of("tmp")); };
    private final class Inner {
        int apply() { return outerCall(); }
    }
    void badAssign() { int level; System.out.println(level); }
    void assignment(int value) { missingLocal = value; System.out.println(missingLocal); }
}
