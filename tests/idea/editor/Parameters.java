package sample;

public final class Parameters {
    // greet|text|"Hello"
    private static String greet() { return "Hello"; }
    // retry|limit|3
    private static boolean retry(int count) { return count < 3; }
    // mark|separator|':'
    private static String mark(String name) { return name + ':'; }
    // enable|fallback|false
    private static boolean enable(boolean first) { return first ? first : false; }
    // price|subtotal|units * cost
    private static int price(int units, int cost) { return units * cost + cost; }
    // mask|low|bits & 255
    private static int mask(int bits) { return bits & 255; }
    // square|area|side * side
    private static int square(int side) { return side * side; }
    // scale|factor|1.5
    private static double scale(double amount) { return amount * 1.5; }
    // positive|test|value > 0
    private static int positive(int value) { return value > 0 ? value : 0; }
    // names|start|"@"
    private static String names(String... values) { return "@" + values[0]; }
    // repeat|extra|4
    private static int repeat(int value) { return value + 4 + 4; }
    // threshold|limit|100L
    private static long threshold(long value) { return Math.min(value, 100L); }

    public static void main(String[] args) {
        int n = 7, c = 5;
        assert greet().equals("Hello");
        assert retry(2) && !retry(3);
        assert mark("key").equals("key:");
        assert !enable(false);
        assert price(n, c) == 40;
        assert mask(258) == 2;
        assert square(n) == 49;
        assert scale(20) == 30;
        assert positive(n) == 7;
        assert names("one", "two").equals("@one");
        assert repeat(2) == 10;
        assert threshold(101) == 100;
    }
}
