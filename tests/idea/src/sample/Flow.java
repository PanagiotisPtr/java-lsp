package sample;

import java.util.*;
import java.util.function.*;
import org.jetbrains.annotations.NotNull;
import org.jetbrains.annotations.Nullable;
import org.jetbrains.annotations.Contract;

final class Flow {
    @Nullable String value;
    @NotNull String required = "ok";

    void set(@Nullable String input) {
        this.required = input;
    }

    int field() {
        return value.length();
    }

    int guardedField() {
        if (value == null) return 0;
        return value.length();
    }

    int safeThis() {
        if (this.value == null) return -1;
        return this.value.length();
    }

    int overwrittenField(@NotNull String input) {
        value = input;
        return value.length();
    }

    int assignedNull() {
        value = null;
        return value.length();
    }

    int unsafeThis() {
        return this.value.length();
    }

    int array(@Nullable int[] items) {
        return items[0];
    }

    int size(@Nullable int[] items) {
        return items.length;
    }

    int unbox(@Nullable Integer number) {
        return number;
    }

    int sum(@Nullable Integer number) {
        return number + 2;
    }

    int safeUnbox(@Nullable Integer number) {
        return number == null ? 0 : number;
    }

    void iterate(@Nullable List<String> names) {
        for (String name : names) System.out.println(name);
    }

    int lock(@Nullable Object gate) {
        synchronized (gate) {
            return 1;
        }
    }

    int notNull(@Nullable String input) {
        if (Objects.nonNull(input)) return input.length();
        return 0;
    }

    int indirect(@Nullable String input) {
        String alias = input;
        if (input == null) return 0;
        return alias.length();
    }

    int inconsistent(@Nullable String input) {
        String alias = input;
        if (alias == null) return input.length();
        return 0;
    }

    int staleAlias(@Nullable String input) {
        String copy = input;
        input = "ready";
        return copy.length();
    }

    int booleanAlias(@Nullable String input) {
        boolean ok = input != null;
        if (ok) return input.length();
        return 0;
    }

    int guardedElse(@Nullable String input, boolean other) {
        if (other || input == null) return -1;
        return input.length();
    }

    int bothBranches(@Nullable String input, boolean other) {
        if (other) input = "yes";
        else input = "no";
        return input.length();
    }

    int whileExit(@Nullable String input) {
        while (input == null) input = "ok";
        return input.length();
    }

    int loop(@Nullable String input) {
        for (int i = 0; i < 10 && input != null; i++) {
            if (input.isEmpty()) break;
            input = input.substring(1);
        }
        return input.length();
    }

    int withAssertion(@Nullable String input) {
        assert input != null;
        return input.length();
    }

    int doubled(@Nullable String input) {
        int n = input.length();
        return input.length() + n;
    }

    int inLambda(@Nullable String input) {
        IntSupplier task = () -> input.length();
        return task.getAsInt();
    }

    Supplier<String> reference(@Nullable String input) {
        return input::trim;
    }

    int nullSwitch(@Nullable String name) {
        return switch (name) {
            case "ABC" -> 1;
            default -> 0;
        };
    }

    int caseNull(@Nullable String name) {
        return switch (name) {
            case null -> 0;
            default -> name.length();
        };
    }

    @Contract("null -> true")
    private static boolean empty(String text) {
        return text == null || text.isEmpty();
    }

    int contract(@Nullable String name) {
        if (empty(name)) return -1;
        return name.length();
    }

    @Contract("null -> fail")
    private static void validate(String text) {
        if (text == null) throw new IllegalArgumentException();
    }

    int afterContract(@Nullable String name) {
        validate(name);
        return name.length();
    }

    @Contract("null -> null; !null -> !null")
    private static String identity(String text) {
        return text;
    }

    int afterIdentity() {
        return identity(null).length();
    }

    @NotNull String safeReturn(@Nullable String input) {
        return input != null ? input : "default";
    }

    int calledWithNull() {
        return Objects.requireNonNull(null).hashCode();
    }
}

