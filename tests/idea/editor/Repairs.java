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
    java.util.Optional<String> optional(String name) { return name; }
    java.util.Optional<Integer> present(int n) { return n; }
    String unwrap(java.util.Optional<String> value) { return value; }
    List<String> fromArray(String[] names) { return names; }
    String[] fromList(List<String> labels) { return labels; }
    int length(List<String> values) { return values.length; }
    int arrayLength(String[] names) { return names.length(); }
    int textLength(String name) { return name.length; }
    String collect(List<String> values) { return values[0]; }
    char first(String text) { return text[0]; }
    boolean truth(Object o) { return o; }
    int number(Object o) { return o; }
    String string(List<String> strings) { return strings; }
    double getFloat(String s) { return s; }
    Integer boxed(String s) { return s; }
    java.util.stream.Stream<String> stream(List<String> words) { return words; }
    List<String> collect(java.util.stream.Stream<String> words) { return words; }
    java.util.Set<String> toSet(List<String> names) { return names; }
    byte small(int n) { return n; }
    java.time.LocalDate date(String iso) { return iso; }
    java.nio.file.Path path(String name) { return name; }
    java.io.File file(Path path) { return path; }
    java.util.Optional<String> absent() { return null; }
    static class MustRun implements Runnable {}
    static class Child extends java.io.FilterReader {}
    static class MissingInit { private final String label; }
    static class NewApi { @Override public String label() { return "ok"; } }
    static class BadFinal { final int id = 1; void run() { id = 2; } }
    static class StaticAccess { String name; static String show() { return name; } }
    static class InstanceCall { String run() { return "ok"; } static String show() { return run(); } }
    static class WrongCount { int f(int a, int b){ return a+b; } int use(){ return f(1); } }
    static class TooMany { int get(int a) { return a; } int use(){ return get(1,2); } }
    static class WrongOrder { void display(String text, int n){} void call(){ display(3, "a"); } }
    static class SwitchMissing { enum Color{RED,GREEN,BLUE} int code(Color color){ return switch(color){case RED -> 1;}; } }
    static class FinalClass extends String {}
    static class WrongThrows implements Runnable { public void run() throws IOException {} }
    static class BadReturn { void work() { return 42; } }
    static class EmptyReturn { String work() { return; } }
    static class MissingThrows { private int size(Path p) { return Math.toIntExact(Files.size(p)); } }
    int access(HiddenApi service) { return service.id; }
    void assign(HiddenApi service) { service.id = 42; }
    String call(HiddenApi service, int id) { return service.label(id); }
    HiddenApi make() { return new HiddenApi(); }
}
class HiddenApi { private int id; private HiddenApi() {} private String label(int id) { return "hello"; } }
