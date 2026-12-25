package sample;

import java.util.List;
import java.util.function.IntSupplier;

final class Patterns {
    static int simple(Object o) {
        if (o instanceof String) {
            String s = (String) o;
            return s.length();
        }
        return -1;
    }

    static int guard(Object o) {
        if (!(o instanceof String)) return -1;
        final String value = (String) o;
        return value.length();
    }

    static int or(Object o, boolean reject) {
        if (reject || !(o instanceof Number)) throw new IllegalArgumentException();
        Number n = (Number) o;
        return n.intValue();
    }

    static int and(Object o, boolean accept) {
        if (o instanceof String && accept) {
            var text = (String) o;
            return text.indexOf('b');
        }
        return -1;
    }

    static int wildcard(Object o) {
        if (o instanceof List<?>) {
            final List<?> list = (List<?>) o;
            return list.size();
        }
        return -1;
    }

    static int arrays(Object o) {
        if (o instanceof int[]) {
            int[] a = (int[]) o;
            return a.length;
        } else if (o instanceof String[]) {
            String[] a = (String[]) o;
            return a.length;
        }
        return -1;
    }

    static int branch(Object o) {
        if (!(o instanceof String)) {
            return 0;
        } else {
            String s = (String) o;
            return s.length();
        }
    }

    static int capture(Object o) {
        if (o instanceof String) {
            final String v = (String) o;
            IntSupplier size = () -> v.length();
            return size.getAsInt();
        }
        return -1;
    }

    static int assignment(Object o) {
        if (o instanceof String) {
            String v = (String) o;
            v = v + v;
            return v.length();
        }
        return -1;
    }

    static int loop(Object[] inputs) {
        int count = 0;
        for (Object input : inputs) {
            if (!(input instanceof Integer)) continue;
            Integer n = (Integer) input;
            count += n;
        }
        return count;
    }

    static int trivia(Object o) {
        if (o instanceof String) { // keep this
            // and this
            String text = (String) o; // keep this too
            return text.length();
        }
        return -1;
    }

    static int parentheses(Object o) {
        if ((o) instanceof String) { String text = (String) (o); return text.length(); }
        return 0;
    }

    static int shadow(Object o) {
        if (o instanceof String) {
            int n = text;
            String text = (String) o;
            return n + text.length();
        }
        return 0;
    }

    private static int text = 42;

    static int replaced(Object o) {
        if (o instanceof String) {
            o = "reassigned";
            String s = (String) o;
            return s.length();
        }
        return 0;
    }

    static int different(Object o, Object b) {
        if (o instanceof String) {
            String s = (String) b;
            return s.length();
        }
        return 0;
    }

    private static int pick(CharSequence cs) { return 1; }
    private static int pick(String s) { return 2; }

    static int wider(Object o) {
        if (o instanceof String) {
            CharSequence s = (String) o;
            return pick(s);
        }
        return -1;
    }

    static int already(Object o) {
        if (o instanceof String str) {
            String s = (String) o;
            return str.length() + s.length();
        }
        return -1;
    }

    static int loopGuard(Object o) {
        while (o instanceof String) {
            String text = (String) o;
            return text.length();
        }
        return 0;
    }

    @SuppressWarnings("PatternVariableCanBeUsed")
    static int suppressed(Object o) {
        if (o instanceof String) {
            String s = (String) o;
            return s.length();
        }
        return -1;
    }

    static int local(Object o) {
        Object input = o;
        if (!(input instanceof Integer)) return 0;
        final Integer number = (Integer) input;
        return number;
    }

    static int fallback(Object o, boolean cond) {
        if (cond || o instanceof String) {
            String s = (String) o;
            return s.length();
        }
        return 0;
    }

    static int stripped(Object o) {
        if (o instanceof java.lang.String) {
            String s = (String) o;
            return s.length();
        }
        return 0;
    }
}
