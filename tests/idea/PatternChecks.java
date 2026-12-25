package sample;

import java.util.List;

public final class PatternChecks {
    public static void main(String[] args) {
        assert Patterns.simple("abc") == 3 && Patterns.simple(null) == -1;
        assert Patterns.guard("abc") == 3 && Patterns.guard(4) == -1;
        assert Patterns.or(7L, false) == 7;
        for (Object input : new Object[] {7, null, "wrong"}) {
            try {
                Patterns.or(input, input instanceof Number);
                throw new AssertionError("guard bypassed");
            } catch (IllegalArgumentException expected) {}
        }
        assert Patterns.and("abc", true) == 1 && Patterns.and("abc", false) == -1;
        assert Patterns.wildcard(List.of(1, 2)) == 2 && Patterns.wildcard(null) == -1;
        assert Patterns.arrays(new int[5]) == 5 && Patterns.arrays(new String[12]) == 12;
        assert Patterns.branch("abc") == 3 && Patterns.branch(null) == 0;
        assert Patterns.capture("abc") == 3 && Patterns.capture(1) == -1;
        assert Patterns.assignment("abc") == 6;
        assert Patterns.loop(new Object[]{1, null, "abc", 2L, 3}) == 4;
        assert Patterns.trivia("abc") == 3;
        assert Patterns.parentheses("abc") == 3;
        assert Patterns.shadow("abc") == 45;
        assert Patterns.replaced("abc") == 10;
        assert Patterns.different("abc", "b") == 1;
        assert Patterns.wider("abc") == 1;
        assert Patterns.already("abc") == 6;
        assert Patterns.loopGuard("abc") == 3 && Patterns.loopGuard(null) == 0;
        assert Patterns.suppressed("abc") == 3;
        assert Patterns.local(5) == 5 && Patterns.local(null) == 0;
        assert Patterns.fallback("abc", false) == 3 && Patterns.fallback(null, false) == 0;
        assert Patterns.stripped("abc") == 3;
    }
}
