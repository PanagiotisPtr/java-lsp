package sample;

import java.io.*;
import java.util.*;
import org.jetbrains.annotations.NotNull;
import org.jetbrains.annotations.Nullable;

public final class Checks {
    int nullable(@Nullable String name) {
        return name.length();
    }

    int safe(@Nullable String name) {
        if (name == null) return 0;
        return name.length();
    }

    int staleGuard(@Nullable String name) {
        if (name == null) return 0;
        name = null;
        return name.length();
    }

    @Nullable String alias(boolean empty) {
        return empty ? null : "available";
    }

    int chained(boolean empty) {
        return alias(empty).length();
    }

    @NotNull String wrongReturn() {
        return null;
    }

    int require(@NotNull String text) {
        return text.length();
    }

    int caller(@Nullable String value) {
        return require(value);
    }

    int explicitGuard(@Nullable String name) {
        Objects.requireNonNull(name);
        return name.length();
    }

    boolean shortCircuit(@Nullable String value) {
        return value != null && !value.isEmpty();
    }

    boolean inverted(@Nullable String value) {
        return value == null && !value.isEmpty();
    }

    boolean known(@NotNull String name) {
        return name != null;
    }

    int leaked(File file) throws IOException {
        InputStream input = new FileInputStream(file);
        return input.read();
    }

    int protectedRead(File file) throws IOException {
        try (InputStream input = new FileInputStream(file)) {
            return input.read();
        }
    }

    int finallyRead(File file) throws IOException {
        InputStream input = new FileInputStream(file);
        try {
            return input.read();
        } finally {
            input.close();
        }
    }

    InputStream ownedByCaller(File file) throws IOException {
        return new FileInputStream(file);
    }

    int borrowed(InputStream input) throws IOException {
        return input.read();
    }

    boolean equal(String left, String right) {
        return left == right;
    }

    boolean empty(List<String> items) {
        return items.size() == 0;
    }

    String unsafeOptional(Optional<String> item) {
        return item.get();
    }

    String safeOptional(Optional<String> item) {
        if (item.isEmpty()) return "";
        return item.get();
    }

    boolean arrays(int[] a, int[] b) {
        return a.equals(b);
    }

    boolean different(int[] a, int[] b) {
        return Arrays.equals(a, b);
    }
}
