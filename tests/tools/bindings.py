"""Compare live Java bindings and diagnostics to the selected JDK's Trees API."""
import argparse
import os
import subprocess
import tempfile
from pathlib import Path
from lsp import Lsp, at
from project_bindings import normalized, definition

REFERENCE = r'''interface Factory<T,A>{
    A make(T value);
    default A make(Producer<? extends T> creator) { return null; }
    interface Producer<T> extends Function<Class<?>,T> {
        T produce(Class<?> c);
        default T apply(Class<?> c) { return produce(c); }
    }
}
class Conversions {
    private <T> T get(Class<?> c){ return null; }
    <A> A use(Factory<?, A> factory) {return factory.make(this::get);}
}'''
CHAIN = r'''class StreamBox<V> {
    static <T> StreamBox<T> defer(Supplier<? extends StreamBox<? extends T>> s){return null;}
    StreamBox<V> switchIfEmpty(StreamBox<? extends V> other){return null;}
    <R> StreamBox<R> flatMap(Function<? super V,? extends StreamBox<? extends R>> fn){return null;}
    StreamBox<V> rescue(Function<Throwable,? extends StreamBox<? extends V>> cb){return null;}
    Object evaluate(){return null;}
    Object test(StreamBox<?> from){
        return from.switchIfEmpty(StreamBox.defer(()->(StreamBox) evaluate()))
            .flatMap(x->evaluate())
            .rescue(ex->{Object value=evaluate();return value==null?null:value;});
    }
}'''
PROGRAM = r'''
import java.util.*;
import java.util.function.*;
import java.util.stream.*;
import java.time.temporal.Temporal;
import java.lang.reflect.Field;
import static java.util.Collections.*;
''' + REFERENCE + CHAIN + r'''
class Diamond {
    interface Source<T> {}
    interface Spec<B,S extends Spec<B,S>> {}
    static class Body<B,S extends Spec<B,S>> implements Spec<B,S> {
        Body(List<B> b) {}
    }
    static class Sender<T> {
        Sender(Source<? extends T> from, Function<Source<T>,Void> to){}
    }
    static class Queue<T> { Queue(Source<T> src){} }
    static class Pair<T,V extends Source<T>> { Pair(Pair<T,V> other){} }
    <B> Spec<B,?> body(List<B> b) {return new Body<>(b);}
    <E> Set<E> tree(SortedSet input) {return new TreeSet<>(input.comparator());}
    <K,V> Map<K,V> table(SortedMap input) {return new TreeMap<>(input.comparator());}
    <E extends Enum<E>> void describe(Consumer<E> c) {}
    void use(Source<?> a,Source<? extends Number> b,Map<String,?> from, Map raw, Pair<?,?> other) {
        Queue<?> q = new Queue<>(a);
        Sender<?> s = new Sender<>(b,t -> {Object data=t;return null;});
        Map<String,?> copy = new LinkedHashMap<>(from);
        Map<String,Object> full = new LinkedHashMap<>(from);
        Map<String,Object> unchecked = new LinkedHashMap<>(raw);
        Pair<?,?> dup = new Pair<>(other);
        describe(e -> {Object value=e;});
    }
}
class Deferred<T> {
   interface Back<T> { void send(T v); }
   interface Two<A,B,C> { C run(A a,B b); }
   static <T> Deferred<T> suspend(Two<? super String,? super Back<? super T>,? extends Object> fn){return null;}
   static <T> Deferred<T> work(Two<String,Back<? super T>,Object> fn){return null;}
   static void consume(java.util.function.Consumer<? super Back<? super Object>> fn){}
   static void consume2(java.util.function.Consumer<Back<? super Object>> fn){}
   static void consume3(java.util.function.Consumer<? super Back<? super Number>> fn){}
   static void use() {
     Deferred<Object> first = suspend((s,reply) -> {Object u=reply;return u;});
     Deferred<Number> second = suspend((s,reply) -> {Object u=reply;return u;});
     Deferred<Object> third = work((s,reply) -> {Object u=reply;return u;});
     consume(a -> { Object b=a; });
     consume2(a -> { Object b=a; });
     consume3(a -> { Object b=a; });
   }
}
class Calls<T> {
    static class Factory<E> { Factory(Class<? extends E> clazz){} }
    Calls(Factory<T> f){}
    Calls(Class<? extends T> k){ this(new Factory<>(k)); }
    Calls() { this((Factory<T>) null); }
}
class Derived extends Calls<Number> {
    Derived() { super(new Factory<>(Integer.class)); }
    Derived(Class<? extends Number> n) {super(n);}
}
class Alternative<T> {
    <E> Alternative(Class<E> c,T a){}
    Alternative(T a) { <String>this(String.class,a); }
}
class Actual<T extends Number>{
  List<? super Object> p;
  List<? super Number> q;
  Actual<? super Number> a;
  Actual<? super Integer> b;
  void check(List<? super Object> l, List<? super Integer> n) {
    Object aa = p, bb=q, cc=a, dd=b, ee=l, ff=n;
    Object aaa = this.p.get(0);
    List<? super Object> x=l;
    List<? super Integer> y=n;
  }
}
class ParameterChecks {
 static <T> T[] sort(T[] array, Comparator<? super T> c) { return array; }
 static <T> void accept(Comparator<T> c){}
 static <T> void use(Consumer<? super T> c){}
 static <T> void use(T val, Consumer<? super T> c){}
 static <T,U> Comparator<T> by(Function<T,U> key) {return null;}
 static <T,U extends Comparable<? super U>> List<T> rec(Function<T,U> key) {return null;}
 static <T> void list(List<T> l) {}
 static <T> void two(Class<? extends T> cls, List<T> xs){}
 static <T> void pair(List<T> xs, Class<? extends T> cls){}
 static <T> void bound(Consumer<? super T> c){use(c);}
 static <T> void call(T[] array, IntFunction<? extends T> gen, Class<? extends T> cls,List<T> xs){
    use(array[0],x->{});
    Consumer<? super T> c = x->{};
    use(array[0], c);
    accept(by(Field::getName));
    list(rec(Field::getName));
    accept(Comparator.comparing((Field f)->f.getName()));
    accept(Comparator.comparing(Field::getName, String::compareToIgnoreCase));
    Arrays.setAll(array,gen);
    Class<?>[] classes = new Class[array.length];
    Arrays.setAll(classes,i->array[i] == null ? null : array[i].getClass());
    two(cls,xs); pair(xs,cls);
    accept(Comparator.comparing(Field::getName));
    Field[] f=sort(Field.class.getDeclaredFields(), Comparator.comparing(Field::getName));
    sort(f, Comparator.comparing(Field::getName));
    Comparator<Field> a = Comparator.comparing(Field::getName);
 }
}
class Helper {
    static <E extends Temporal & Comparable<? super E>> E cast(Temporal t){return null;}
}
class Limits<T extends Enum> extends Helper {
    Class<T> type;
    T parse(String value) {return (T) Enum.valueOf(type,value);}
    <E> Collection<E> raw(EnumSet s,Class<? extends Enum> cls){
        Collection<E> copy = EnumSet.copyOf(s);
        return copy;
    }
    static <E extends Enum<E>> void call(Consumer<E> c) {}
    static <E extends Temporal & Comparable<? super E>> E next(E t, int day){return null;}
    static void run(List<Object> a,Temporal t) {
        call(a::add);
        t=next(cast(t),2);
    }
}
class Pipeline<T> {
    <R> Pipeline<R> flatten(Function<? super T,? extends Iterable<? extends R>> mapper) {return null;}
    Pipeline<T> after(Consumer<T> fn){return null;}
    static class Mapper implements Function<String,List<? extends Number>> {
         public List<? extends Number> apply(String s){return null;}
    }
    static Pipeline<Number> use(Pipeline<String> p, Mapper mapper) {
        return p.flatten(mapper).after(n -> n.intValue());
    }
}
class CollectorUse {
  Collection<List<String>> f(Stream<ArrayList<String>> stream){return stream.collect(Collectors.toList());}
  List<CharSequence> g(Stream<String> stream) {return stream.collect(Collectors.toList());}
  Set<CharSequence> h(Stream<String> stream){ return stream.collect(Collectors.toSet()); }
}
interface Signal<T> {}
class Branch<T> implements Signal<T>{
    <U> Branch<U> flat(Function<T,? extends Signal<? extends U>> f){return null;}
    Branch<T> or(Signal<? extends T> other){return null;}
    static <T> Branch<T> item(T x){return null;}
    static <T> Branch<T> empty(){return null;}
    static <T> Branch<T> supply(Supplier<? extends T> fn){return null;}
    static Signal<? extends Number> run(Branch<String> source, boolean b, Integer i, Number n){
        return source.flat(s->{
            if(s==null)return Branch.empty();
            return b? Branch.item(i) : Branch.item(n);
        }).or(Branch.supply(()->b? i:n));
    }
}
class Bounds {
    interface L {}
    interface R {}
    static <T extends L & R> List<T> create(){return null;}
    static <T extends L & R> T foo(){return null;}
    static <T extends L & R> void both(List<T> l) {}
    static void use(){
        Object a=create();
        List<?> b=create();
        Object c=foo();
        both(create());
    }
    static Object anon=new Runnable() {public void run(){int x=getClass().hashCode();}};
}
class Chain<V> {
    static <T> Chain<T> from(Iterable<? extends T> other) {return null;}
    static <T> Chain<T> empty(){return null;}
    static <T> Chain<T> defer(Supplier<? extends Chain<? extends T>> builder) {return null;}
    <U> Chain<U> flat(Function<? super V, ? extends Iterable<? extends U>> f){return null;}
    <U> Chain<U> map(Function<? super V, ? extends U> f){return null;}
    Chain<V> notify(Consumer<? super V> c){return null;}
    <U> Chain<U> then(Chain<U> next){return null;}
    static void send(Chain<? extends Number> arg){}
    static void body(Iterable<? extends Iterable<? extends Number>> d, List<String> s, Chain<String> probe, Chain<Integer> p) {
        send(from(d).flat(Function.identity()));
        send(from(d).flat(x->x));
        Object mapped=from(d).map(x->from(x).notify(n->{}));
        Object b=from(s!=null?s:Collections.emptyList()).map(String::length);
        Object e=(s==null?probe:Chain.empty()).notify(x->{});
    }
    static Chain<Number> create(Chain<String> p){
        return defer(()->{return p.map(value->Integer.valueOf(value));});
    }
    static Chain<Number> nested(Chain<String> p){
        return p.then(defer(()->{return p.map(value->Integer.valueOf(value));}));
    }
    static Iterable<? extends Number> may(){return null;}
    static Object complex(Chain<String> p) {return p.flat(s->{return may();});}
    static Chain<? extends Number> get(Chain<Object> p) {
        return p.flat(o -> {return Arrays.asList(1);});
    }
    static class Attr<T>{ static Attr<Boolean> flag; }
    static <T> T scan(Attr<T> name){return null;}
    static void use(){Object b=scan(Attr.flag);}
}
class Base { String getName() {return "";} }
class Ordering extends Base {
    List<String> getParts(){return null;}
    int compare(Ordering other) {
        return Comparator.comparing(Ordering::getName, String::compareToIgnoreCase)
             .thenComparing(Ordering::getParts,Comparator.comparingInt(List::size))
             .thenComparing(Ordering::getParts,(xs,ys)->{
                 String s=xs.stream().map(String::trim).collect(Collectors.joining(","));
                 String t=ys.stream().map(String::trim).collect(Collectors.joining(","));
                 return s.compareTo(t);
             }).compare(this,other);
    }
}
class Work<V> {
    interface Out<T> {}
    interface In<T> extends Out<T> {
        static <T> In<T> empty(){return null;}
        static <T> In<T> of(T item){return null;}
        <R> In<R> flatMap(Function<T,? extends Out<? extends R>> f);
    }
    static <T> In<T> produce(Supplier<? extends Out<? extends T>> factory){return null;}
    static <T> In<T> compute(In<T> items,boolean condition){
        return items.flatMap(item->{
            if(condition) return In.empty();
            return In.of(item);
        });
    }
    static In<String> check(In<String> items,boolean condition) {
        return items.flatMap(value->{
            if(condition) return In.empty();
            return In.of(value.trim());
        });
    }
    static In<Void> nested(boolean condition) {
        return produce(()->{
            if(condition) return In.empty();
            try {return In.empty();}catch (RuntimeException ex){return In.empty();}
        });
    }
    static <E> ThreadLocal<E> thread(Supplier<E> s){return null;}
    ThreadLocal<Map<String,Object>> initial = thread(HashMap::new);
    void f(){
        ThreadLocal<Map<String,Object>> t = ThreadLocal.withInitial(HashMap::new);
    }
    interface Self<S extends Self<S>> {
        <B extends S> B fluent();
        S self();
    }
    static void use(Self<?> receiver) {
        receiver.fluent();
        receiver.self().self().self();
    }
}
interface Wide { int id(); }
interface Other { int id(); String toString(); }
interface Narrow extends Wide { int id(); }
interface Child extends Wide, Other {}
interface Alt extends Other, Wide {}
interface Mixed extends Narrow, Other, Wide {}
interface Use extends Wide, Other { default int count() {return id();} }
class Probe<L> {
    int inherited(Child v, Alt w, Mixed m, Map<?,?> map) {
        return v.id() + w.id() + m.id() + map.hashCode() + v.toString().length();
    }
    interface Sink<T,E extends Throwable> { void accept(T x) throws E; }
    public static <T> T raise(Throwable t){ return null; }
    class Inner { Inner(){this(Probe::raise);} Inner(Sink<Throwable,Exception> s){} }
    Inner member() {return null;}
    List<Inner> innerList() {return null;}
    void inner(){Object i = member(); Object j = innerList().get(0);}
    static <T> T call(Supplier<T> cb) {return null;}
    static <T> List<T> from(List<? extends T> l){return null;}
    static <T> List<T> create(T value) {return null;}
    static <T> void use(T value) {}
    static void inference(List raw, List<?> list, List<? extends Number> nums, Class<?> c, Class<? extends Number> n) {
        use(fromClass(c));
        use(list.get(0));
        use(fromClass(n));
        Object wrapped = create(fromClass(c));
        Object rawCapture = create(list.get(0));
        Object bounded = create(nums.get(0));
        List<Number> target = create(fromClass(n));
        Object unknown = from(list);
        Object retained = from(nums).stream().findFirst();
        List<Number> exact = from(nums);
        List<? extends Number> projected = from(nums);
        List<Object> top = Collections.unmodifiableList(list);
        Object unbounded = Collections.unmodifiableList(list);
        Set<String> copy = Stream.of("one").collect(Collectors.toCollection(LinkedHashSet::new));
        List<String> mutable = Stream.of("two").collect(Collectors.toCollection(ArrayList::new));
        call(() -> null);
        Object erased = from(raw);
        List<String> assigned = from(raw);
    }
    static String pick(long n) { return ""; }
    static Object pick(Integer n) { return null; }
    static double pick(double... n) { return 0; }
    static <T extends Comparable<? super T>> T best(List<? extends T> xs) {
        return xs.get(0);
    }
    static class Parent<T> { T id(T x) { return x; } }
    static class Derived extends Parent<String> {}
    static String choose(String x) {return x;}
    static Object choose(Object x) {return x;}
    static <T> T apply(T x, UnaryOperator<T> op) {return op.apply(x);}
    interface Lookup { <T> T find(Class<T> type); }
    interface NamedLookup extends Lookup {}
    static <T> T fromClass(Class<T> type) { return null; }
    static <T> List<T> wrapped(Class<T> type) { return null; }
    static void captures(NamedLookup lookup, java.lang.reflect.Constructor<?> ctor, List<?> list, List<? extends Number> nums, Map<?,?> map,
                         Class<?> type, java.lang.reflect.TypeVariable<?> param, StringBuilder sb) {
        Iterator<?> it = list.iterator();
        Object element = it.next();
        Objects.equals(list.get(0), nums.get(1));
        Object entry = map.entrySet();
        Object variables = type.getTypeParameters();
        Object base = type.getSuperclass();
        Object generic = param.getGenericDeclaration();
        Object runtime = list.getClass();
        Object projected = fromClass(type);
        Object inherited = lookup.find(type);
        Deprecated anno = ctor.getAnnotation(Deprecated.class);
        List<?> wrapped = wrapped(element.getClass());
        Class<?> parent = element.getClass().getSuperclass();
        Objects.equals(true ? list.get(0) : null, (nums.get(0)));
        Objects.equals(fromClass(type), wrapped(type));
        int len = sb.length() + sb.charAt(0);
        IntFunction<char[]> make = char[]::new;
        String[] copy = new String[1].clone();
        class Local {}
        Local local = new ArrayList<Local>().get(0);
    }
    int work(List<String> strings) {
        String a = pick(1);
        Object b = pick(Integer.valueOf(0));
        double c = pick(1,2);
        String result = strings.stream().map(String::trim).collect(Collectors.joining(","));
        String mapped = strings.stream().map(s -> s.trim()).findFirst().orElse("");
        String head = best(strings);
        String hello = new Derived().id("hi");
        Function<String,String> ref = Probe::choose;
        Supplier<ArrayList<String>> make = ArrayList::new;
        Comparator<String> comparator = String::compareTo;
        List<String> copied = new ArrayList<>(singletonList(ref.apply(hello)));
        String reduced = apply(choose(null), x -> x.toUpperCase(Locale.ROOT));
        return a.length() + head.length() + result.length() + mapped.length() + hello.length()
               + b.hashCode() + make.get().size() + comparator.compare(a,head)
               + copied.get(0).length() + reduced.length() + (int)c;
    }
}
'''
FEATURES = {
    9: 'class Nine { List<String> make(){return List.of("item");} }',
    10: 'class Ten { int size(){var names = List.of("one"); return names.get(0).length();} }',
    11: 'class Eleven { String trim(String t){return t.strip().repeat(2);} }',
    14: 'class Choice { int run(int i) {return switch(i){case 0 -> Math.abs(i); default -> i;};}}',
    15: 'class Text { String name() { return """\n  text\n  """.strip(); }}',
    16: '''record Item(String id) {}
        class Pattern { int run(Object x) {if (!(x instanceof Item it)) return 0; return it.id().length();} }''',
    17: '''sealed interface Token permits Word, End {}
        record Word(String s) implements Token {}
        final class End implements Token {}''',
    21: '''class Guard { int size(Token t) {
        return switch (t) {
            case Word(String s) when !s.isEmpty() -> s.length();
            case Word w -> w.s().length();
            case End e -> 0;
        };
    } String head(List<String> names){return names.getFirst();} }''',
    25: '''class Early { Early(String s){ if(s.isEmpty()) throw new IllegalArgumentException(); super(); }}''',
}
# The exact same symbols can be absent, preview or stable on different JDKs.
PLATFORM = {
    "Shadow": "class Probe<StringTemplate> { StringTemplate value; void f() { class ScopedValue {} ScopedValue s=null; } }",
    "Record": "class Probe { java.lang.Record rec; }",
    "Thread": "class Probe { boolean test(Thread t) { return t.isVirtual(); } }",
    "MemorySegment": "class Probe { java.lang.foreign.MemorySegment memory; }",
    "Api": "class Probe { boolean f(Module mod) { return mod.isNativeAccessEnabled(); } }",
    "Ref": "class Probe { java.util.function.Predicate<Module> p=Module::isNativeAccessEnabled; }",
    "StringTemplate": "class Probe {StringTemplate t;}",
    "StringTemplateStatic": "class Probe {Object f(){ return StringTemplate.STR; } }",
    "StructuredTaskScope": "class Probe { java.util.concurrent.StructuredTaskScope scope; }",
    "ScopedValue": "class Probe { ScopedValue<String> x; }",
    "Stream": "class Probe{ java.util.stream.Gatherer g; }",
    "Buffered": "class Probe{ Object open(){return java.lang.classfile.ClassFile.of();} }",
    "FileChannel": "class Probe {Object f(java.nio.channels.FileChannel c) throws Exception {return c.map(null,0,1);} }",
    "FileChannelWithArena": "class Probe {Object f(java.nio.channels.FileChannel c) throws Exception {return c.map(null,0,1,null);} }",
    "PreviewFactory": "class Probe {Object allocate() {return java.lang.foreign.Arena.ofAuto();} }",
    "PreviewField": "class Probe {Object v = java.lang.foreign.ValueLayout.JAVA_INT;}",
    "Class": "class Probe {boolean test(Class<?> c){ return c.isUnnamedClass(); }}"
}

NEGATIVE = {
    "collectorTarget": """import java.util.*; import java.util.stream.*;
        class Probe { Collection<Number> f(Stream<String> s) { return s.collect(Collectors.toList()); }}""",
    "badBranches": """import java.util.function.*;
        class Probe<T> {
            <U> Probe<U> flat(Function<T,? extends Probe<? extends U>> f){return null;}
            Probe<T> other(Probe<? extends T> other){return null;}
            static <T> Probe<T> item(T x){return null;}
            void run(Probe<String> p, boolean b, Integer i, Number n) {
                p.flat(s -> b ? item(i) : item(n)).other(item("bad"));
            }
        }""",
    "consumerBound": """import java.util.*; import java.util.function.*;
        class Probe { static <E extends Enum<E>> void call(Consumer<E> c){}
        void run(List<String> strings){call(strings::add);}}""",
    "returnBound": """import java.time.temporal.Temporal;
        class Probe { static <E extends Number & Comparable<? super E>> E cast(Temporal t){return null;}
        static <E extends Number & Comparable<? super E>> E next(E t, int day){return null;}
        void test(Temporal t,String s){s=next(cast(t),2);} }""",
    "badRaw": """import java.util.*;
        class Probe { String f(EnumSet raw){return EnumSet.copyOf(raw);} }""",
    "referenceArg": "import java.util.function.*;\n" + REFERENCE.replace("get(Class<?> c)", "get(int c)"),
    "referenceTie": "import java.util.function.*;\n" + REFERENCE.replace("A make(T value);", "A make(T value); A make(UnaryOperator<Class<?>> c);"),
    "typedChain": "import java.util.function.*;\n" + CHAIN.replace("(StreamBox) evaluate()", "(StreamBox<Object>) evaluate()").replace("StreamBox<?> from", "StreamBox<Object> from"),
    "conversion": 'class Probe { int f(){return "text";} }',
    "badTarget": """class Probe<L> {
         interface Sink<T,E extends Throwable> { void run(T x)throws E; }
         public static <T> T raise(String s){ return null; }
         class Inner { Inner(){this(Probe::raise);} Inner(Sink<Throwable,Exception> s){} }
    }""",
    "access": 'class A { private void f(){} } class Probe { void g(A a){ a.f(); } }',
    "array": 'class Probe { int[] x = new String[1]; }',
    "ambiguous": 'class Probe { void n(Integer x){} void n(String x){} void f(){n(null);} }',
    "flow": 'class Probe { int f(boolean cond){int i; if(cond) i=0; return i;} }',
    "unreachable": 'class Probe { void f(){return; int unreachable=0;} }',
    "checked": 'class Probe { void f(){new java.io.FileInputStream("file");} }',
    "capture": 'class Probe {void f(java.util.List<?> xs){xs.add("text");}}',
    "generic": 'class Probe {<T extends Number> void f(T x){} void use(){f("x");}}',
    "override": 'class Probe { @Override public String absent(){return "";} }',
    "lambda": 'class Probe { java.util.function.Function<Integer,String> f = x -> x+1; }',
    "clash": 'class Probe { int id(int x){return x;} void id(int x){} }',
    "return": 'class Probe { boolean test(int n){ if(n==3) return true; } }',
    "final": 'class Probe {void test(){final int x=1;x=2;}}',
}


RAW_ENUM = """import java.util.*;
class Raw { <E> Collection<E> of(Class<? extends Enum> c) { return EnumSet.noneOf(c); }}"""


def cases(v, negatives, compiler8):
    program = PROGRAM if compiler8 else PROGRAM + RAW_ENUM.split(";",1)[1]
    yield "calls", program + "\n".join(s for release, s in FEATURES.items() if v >= release)
    if negatives:
        yield from NEGATIVE.items()
        if v >= 14:
            for name, code in PLATFORM.items():
                yield "platform" + name, code
        if compiler8:
            yield "rawEnum", RAW_ENUM
        if v >= 17:
            yield "permits", "sealed interface Shape permits Box {} final class Box implements Shape {} final class Ball implements Shape {}"
        if v >= 21:
            yield "sealed", FEATURES[17] + "class Probe {int f(Token t){return switch(t){case End e -> 1;};}}"
    if v < 11:
        yield "api11", 'class Probe { String f(){return " x ".strip();} }'
    if v < 16:
        yield "record", 'record Probe(int value) {}'
    if v < 21:
        yield "api21", 'class Probe {String f(java.util.List<String> xs){return xs.getFirst();}}'


def compare(home, modes, negatives, work):
    work = Path(work)
    subprocess.run([home/"bin/javac", "-cp", home/"lib/tools.jar", "-d", work, "tests/compiler/Bindings.java"], check=True)
    cmd = [home/"bin/java", "-cp", os.pathsep.join([str(work), str(home/"lib/tools.jar")]), "Bindings"]
    suite = {}
    for version, mode in modes:
        suite[version] = []
        for name, code in cases(version, negatives, (home / "jre/lib/rt.jar").exists()):
            path = work / str(version) / name / "Probe.java"
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(code)
            cmd.extend([mode, path])
            suite[version].append((name, path, code))
    results = {}
    for line in subprocess.check_output(cmd, text=True).splitlines():
        kind, *data = line.split("\t")
        if kind == "file":
            case = results[Path(data[0])] = []
        else:
            case.append((kind, data))
    failed = 0
    for v, items in suite.items():
        bad = calls = errors = 0
        with Lsp(options={"javaHome": str(home), "release": v}) as lsp:
            lsp.ready()
            for name, path, code in items:
                uri = path.as_uri()
                lsp.open(uri, code)
                diags = [d for d in lsp.diagnostics(uri) if d["severity"] == 1]
                want = [row for kind, row in results[path] if kind == "error"]
                if name == "calls":
                    assert not want, want
                elif name.startswith("platform"):
                    preview = any("preview" in d[1] for d in want)
                    if preview != any(d["code"] == "java.preview" for d in diags):
                        print(v, name, "javac preview", want, "Rust", diags[:2])
                        bad += 1
                else:
                    assert want, name
                if bool(diags) != bool(want) or (want and int(want[0][0]) not in {d["range"]["start"]["line"]+1 for d in diags}):
                    print(v, name, "javac", want[:1], "server", [(d["code"], d["message"]) for d in diags[:3]])
                    bad += 1
                errors += bool(want)
                for kind, row in results[path]:
                    if kind == "error":
                        continue
                    offset, owner, member, descriptor, result, arguments, target = row
                    args = at(uri, code, int(offset))
                    data = lsp.call("javaLsp/resolve", args) or {}
                    got = [data.get(key) for key in ("owner", "name", "descriptor")]
                    params = "|".join(data.get("arguments") or [])
                    if ((owner != "-" and got != [owner, member, descriptor]) or
                        (result != "-" and normalized(result) != normalized(str(data.get("result")))) or
                        (arguments != "-" and normalized(arguments) != normalized(params))):
                        print(v, name, args["position"], kind, row[:6], "server", data)
                        bad += 1
                    if target != "-" and (diff := definition(lsp, args, target)):
                        print(v, name, args["position"], kind, member, "definition", diff)
                        bad += 1
                    calls += 1
                lsp.close(uri)
        print(f"Java {v}: {calls} bindings, {errors} negative programs, {bad} differences")
        failed += bad
    return failed


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--home", type=Path, default=Path(os.environ.get("JAVA_HOME", "")))
    cli.add_argument("--releases", default="native")
    cli.add_argument("--full", action="store_true", help="Check all negative programs on every release")
    args = cli.parse_args()
    home = args.home.resolve()
    if args.releases == "native":
        raw = "8" if (home/"jre/lib/rt.jar").exists() else (home / "release").read_text().split('JAVA_VERSION="')[1].split('"')[0]
        modes = [(int(raw.removeprefix("1.").split(".")[0]), "native")]
    else:
        releases = list(map(int, args.releases.split("-")))
        modes = [(n, str(n)) for n in range(releases[0], releases[-1]+1)]
    with tempfile.TemporaryDirectory() as work:
        raise SystemExit(bool(compare(home, modes, args.full or len(modes)==1, work)))
