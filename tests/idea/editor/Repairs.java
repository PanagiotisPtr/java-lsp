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
}
