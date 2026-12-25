package sample;

import java.io.Serializable;

final class Bounds {
    private static final int CAP = Integer.MAX_VALUE;
    private static final long LOW = Long.MIN_VALUE;
    private static final int UPPER = 248, LOWER = 247;

    int bound(int n) {
        return Math.min(n, CAP);
    }

    long floor(long n) {
        return Math.max(LOW, n);
    }

    int clamp(int n) {
        return Math.min(n, 65536);
    }

    long widen(long n) {
        return Math.min(n, CAP);
    }

    boolean fixed() {
        return !Serializable.class.isAssignableFrom(Class.class);
    }

    boolean dynamic(Class<?> x) {
        return Serializable.class.isAssignableFrom(x);
    }

    int classify(int n) {
        if (n >= LOWER) {
            if (n == LOWER) return 1;
            if (n >= UPPER && n < 256) return 2;
        }
        return 0;
    }

    boolean impossible(int n) {
        if (n > 10) return n < 5;
        return n == 0;
    }

    boolean index(String s) {
        int n = s.lastIndexOf('.');
        return n != -1 && s.length() > n;
    }

    boolean other(String s, String next) {
        int n = s.lastIndexOf('.');
        s = next;
        return n != -1 && s.length() > n;
    }

    boolean substring(String s, String sep) {
        int n = s.lastIndexOf(sep);
        return n != -1 && s.length() > n;
    }

    int reset(int n, int next) {
        if (n > 10) {
            n = next;
            if (n < 5) return -1;
        }
        return n;
    }
}
