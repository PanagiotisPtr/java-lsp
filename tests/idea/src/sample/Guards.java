package sample;

import java.util.Objects;
import org.jetbrains.annotations.*;

final class Guards {
    @Nullable String field;

    @Nullable int primitive(@NotNull int i) {
        return i;
    }

    int length(int @Nullable [] items) {
        return items.length;
    }

    int element(int @Nullable [] items) {
        return items[0];
    }

    String first(@Nullable String[] elements) {
        return elements[0];
    }

    @NotNull String value(@Nullable String[] elements) {
        return elements[0];
    }

    boolean flag(@Nullable Boolean enabled) {
        if (enabled) return false;
        return enabled;
    }

    boolean test(@Nullable Integer number) {
        return number == 1;
    }

    String text(@Nullable Integer number) {
        return "number=" + number;
    }

    long negate(@Nullable Integer number) {
        return -number;
    }

    void pass(@Nullable Integer number) {
        primitive(number);
    }

    void local(@Nullable Integer number) {
        int gone = number;
        System.out.println(gone);
    }

    int expect(@Nullable String name) {
        @NotNull String result = name;
        return result.length();
    }

    int wrongType(@Nullable String text) {
        if (text == null) return text.length();
        return 0;
    }

    int safe(@Nullable String text) {
        String copy = text;
        boolean missing = copy == null;
        if (!missing) return text.length();
        return 0;
    }

    int changed(@Nullable String text) {
        boolean ok = text != null;
        text = field;
        return ok ? text.length() : 0;
    }

    int overwritten(@Nullable String text) {
        boolean ok = text != null;
        if (ok) text = null;
        return text.length();
    }

    int calls() {
        if (field == null) return 0;
        modify();
        return field.length();
    }

    void modify() {
        field = null;
    }

    @Contract("!null -> true; null -> false")
    static boolean usable(String s) {
        return s != null;
    }

    @Contract("_, null -> fail")
    static void validate(int index, String s) {
        if (s == null) throw new IllegalStateException(Integer.toString(index));
    }

    @Contract("_, _ -> param2")
    static String result(int index, String s) {
        return s;
    }

    int reverse(@Nullable String input) {
        if (!usable(input)) return 0;
        return input.length();
    }

    int saved(@Nullable String input) {
        boolean ok = usable(input);
        return ok ? input.length() : 0;
    }

    int validated(@Nullable String input) {
        validate(2, input);
        return input.length();
    }

    int forwarded(@Nullable String input) {
        return result(2, input).length();
    }

    void failed() {
        validate(2, null);
    }

    int alternative(@Nullable String input) {
        return Objects.requireNonNullElse(input, "empty").length();
    }

    int conditional(@Nullable String input) {
        if (input == null || input.isBlank()) return -1;
        return input.length();
    }

    int loopBreak(@Nullable String input) {
        while (input != null) {
            if (input.isEmpty()) break;
            input = null;
        }
        return input.length();
    }

    int postTest(@Nullable String input) {
        do {
            if (input == null) input = field;
        } while (input == null);
        return input.length();
    }
}
