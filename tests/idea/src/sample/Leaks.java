package sample;

import java.io.*;
import java.nio.file.*;
import java.util.*;
import java.util.stream.*;

final class Leaks {
    private InputStream field;

    int basic(Path path) throws IOException {
        InputStream input = Files.newInputStream(path);
        return input.read();
    }

    long lines(Path path) throws IOException {
        return Files.lines(path).filter(s -> !s.isBlank()).count();
    }

    long protectedLines(Path path) throws IOException {
        try (Stream<String> lines = Files.lines(path).map(String::trim)) {
            return lines.count();
        }
    }

    Stream<String> returned(Path path) throws IOException {
        return Files.lines(path).filter(s -> !s.isEmpty());
    }

    List<Path> children(Path root) throws IOException {
        return Files.list(root).toList();
    }

    void walk(Path root) throws IOException {
        Files.walk(root).forEach(System.out::println);
    }

    void closed(Path path) throws IOException {
        Files.lines(path).close();
    }

    void owned(Path path) throws IOException {
        field = Files.newInputStream(path);
    }

    InputStream alias(Path path) throws IOException {
        InputStream a = Files.newInputStream(path);
        InputStream b = a;
        return b;
    }

    void escape(Path path, List<InputStream> handles) throws IOException {
        handles.add(Files.newInputStream(path));
    }

    void borrowed(InputStream stream) throws IOException {
        System.out.println(stream.read());
    }

    void passed(Path path) throws IOException {
        borrowed(Files.newInputStream(path));
    }

    void close(InputStream stream) throws IOException {
        stream.close();
    }

    void consumed(Path path) throws IOException {
        close(Files.newInputStream(path));
    }

    void partial(Path path, boolean needed) throws IOException {
        InputStream in = Files.newInputStream(path);
        if (needed) in.close();
    }

    void early(Path path, boolean skip) throws IOException {
        InputStream in = Files.newInputStream(path);
        if (skip) return;
        in.close();
    }

    int conditional(Path a, Path b, boolean first) throws IOException {
        try (InputStream input = first ? Files.newInputStream(a) : Files.newInputStream(b)) {
            return input.read();
        }
    }

    int wrapped(Path path) throws IOException {
        BufferedReader reader = new BufferedReader(new FileReader(path.toFile()));
        return reader.read();
    }

    String memory(byte[] bytes) throws IOException {
        StringWriter writer = new StringWriter();
        writer.write(new String(bytes));
        return writer.toString();
    }

    int copied(Path path) throws IOException {
        InputStream input = Files.newInputStream(path);
        InputStream second = input;
        second.close();
        return 1;
    }

    void scanner(Path path) throws IOException {
        Scanner scan = new Scanner(path);
        System.out.println(scan.next());
    }

    void system() {
        Scanner scan = new Scanner(System.in);
        System.out.println(scan.next());
    }

    void ordinary(List<String> strings) {
        strings.stream().filter(s -> !s.isEmpty()).forEach(System.out::println);
    }

    void finallyCloses(Path path) throws IOException {
        InputStream in = null;
        try {
            in = Files.newInputStream(path);
            in.read();
        } finally {
            if (in != null) in.close();
        }
    }
}
