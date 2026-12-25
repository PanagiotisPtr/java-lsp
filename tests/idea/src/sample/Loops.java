package sample;

import java.util.*;

public final class Loops {
    public static int sum(int[] values) {
        int total = 0;
        for (int i = 0; i < values.length; i++) total += values[i];
        return total;
    }
    public static int squares(int[] data) {
        int sum = 0;
        for (int index = 0; index < data.length; ++index) {
            sum += data[index] * data[index];
        }
        return sum;
    }
    public static String concat(String[] words) {
        StringBuilder builder = new StringBuilder();
        for (int i = 0; i < words.length; i++) {
            final String next = words[i];
            if (next.isEmpty()) continue;
            builder.append(next);
        }
        return builder.toString();
    }
    public static int cached(int[] entries) {
        int sum = 0;
        for (int i = 0, last = entries.length; i < last; ++i) {
            sum += entries[i];
        }
        return sum;
    }
    public static int matrix(int[][] rows) {
        int sum = 0;
        for (int i = 0; i < rows.length; i++) {
            int[] row = rows[i];
            sum += row.length;
        }
        return sum;
    }
    public static <T> T first(T[] values) {
        for (int i = 0; i < values.length; i++) {
            T current = values[i];
            if (current != null) return current;
        }
        return null;
    }
    public static int conflict(int[] values, int value, int element) {
        for (int i = 0; i < values.length; i++) {
            int item = 2 * values[i];
            element += value + item;
        }
        return element;
    }
    public static int fieldCount;
    public static void update(int[] values) {
        for (int i = 0; i < values.length; i++) values[i]++;
    }
    public static int at(int[] values) {
        for (int i = 0; i < values.length; i++) if (values[i] > 0) return i;
        return -1;
    }
    public static void skip(int[] data) {
        for (int i = 1; i < data.length; i++) fieldCount += data[i];
    }
    public static int zipped(int[] data, int[] ids) {
        int total = 0;
        for (int i = 0; i < data.length; i++) total += data[i] * ids[i];
        return total;
    }
    public static int copied(int[] data) {
        int total = 0;
        for (int i = 0; i < data.length; i++) {
            data = new int[] {4};
            total += data[i];
        }
        return total;
    }
    public static int comments(int[] data) {
        int total = 0;
        for (int i = 0; /* limit */ i < data.length; i++) total += data[i];
        return total;
    }
    public static int lengths(Iterable<String> names) {
        int total = 0;
        for (Iterator<String> it = names.iterator(); it.hasNext();) {
            final String name = it.next();
            total += name.length();
        }
        return total;
    }
    public static int positive(Collection<Integer> nums) {
        int sum = 0;
        for (Iterator<Integer> it = nums.iterator(); it.hasNext(); ) {
            int n = it.next();
            if (n > 0) sum += n;
        }
        return sum;
    }
    public static String join(List<String> strings) {
        StringBuilder b = new StringBuilder();
        for (Iterator<String> it = strings.iterator(); it.hasNext();) b.append(it.next());
        return b.toString();
    }
    public static <T> int each(Iterable<T> list) {
        int count = 0;
        for (Iterator<T> it = list.iterator(); it.hasNext();) {
            if (it.next() != null) count++;
        }
        return count;
    }
    public static String raw(List list) {
        StringBuilder b = new StringBuilder();
        for (Iterator it = list.iterator(); it.hasNext();) {
            String name = (String) it.next();
            b.append(name);
        }
        return b.toString();
    }
    public static int wildcard(List<? extends Number> nums) {
        int sum = 0;
        for (Iterator<? extends Number> iterator = nums.iterator(); iterator.hasNext();) {
            sum += iterator.next().intValue();
        }
        return sum;
    }
    public static int entries(Map<String, Integer> items) {
        int count = 0;
        for (Iterator<String> it = items.keySet().iterator(); it.hasNext();) {
            String key = it.next();
            count += key.length();
        }
        return count;
    }
    public static void remove(List<String> names) {
        for (Iterator<String> it = names.iterator(); it.hasNext();) {
            if (it.next().isEmpty()) it.remove();
        }
    }
    public static int later(Iterable<Integer> nums) {
        int n = 0;
        for (Iterator<Integer> it = nums.iterator(); it.hasNext();) {
            n += fieldCount++;
            n += it.next();
        }
        return n;
    }
    public static int guarded(Collection<Integer> nums, boolean stop) {
        int n = 0;
        for (Iterator<Integer> it = nums.iterator(); it.hasNext();) {
            if (stop) break;
            n += it.next();
        }
        return n;
    }
    public static int indexed(List<String> names) {
        int n = 0;
        for (int i = 0; i < names.size(); i++) n += names.get(i).length();
        return n;
    }
    public static int arrayList(ArrayList<String> names) {
        int n = 0;
        for (int i = 0; i < names.size(); i++) {
            String name = names.get(i);
            n += name.length();
        }
        return n;
    }
    public static int nonIterable(Cursor cursor) {
        int n = 0;
        for (Iterator<Integer> it = cursor.iterator(); it.hasNext();) n += it.next();
        return n;
    }
    public interface Cursor { Iterator<Integer> iterator(); }

    private final int[] limits = {3, 5, 9};
    public int maximum() {
        int max = 0;
        for (int i = 0; i < limits.length; i++) {
            int value = limits[i];
            max = Math.max(value, max);
        }
        return max;
    }
    public static int automatic(int[] values) {
        int n = 0;
        for (var i = 0; i < values.length; i++) n += values[i];
        return n;
    }
    public static int calls;
    private static List<String> source() {
        calls++;
        return Arrays.asList("a", "cat");
    }
    public static String factory() {
        StringBuilder text = new StringBuilder();
        for (Iterator<String> it = source().iterator(); it.hasNext();) text.append(it.next());
        return text.toString();
    }
    public static int names(List<String> strings) {
        int total = 0;
        for (var it = strings.iterator(); it.hasNext();) {
            var next = it.next();
            total += next.length();
        }
        return total;
    }
    private static int score(Number n) { return 1; }
    private static int score(Integer n) { return 2; }
    public static int inferred(Iterable<Integer> numbers) {
        int sum = 0;
        for (Iterator<? extends Number> it = numbers.iterator(); it.hasNext();) {
            var n = it.next();
            sum += score(n);
        }
        return sum;
    }
    public static int bound(int[] values) {
        int total = 0;
        final int count = values.length;
        for (int i = 0; i < count; i++) total += values[i];
        return total;
    }
    public static int pending(Iterable<Integer> numbers) {
        int total = 0;
        int[] values = new int[8];
        for (Iterator<Integer> it = numbers.iterator(); it.hasNext();) {
            values[total++] = it.next();
        }
        return total;
    }
}
