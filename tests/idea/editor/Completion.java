package sample;

import java.util.List;
import java.util.stream.Stream;

final class Completion {
    String string(String s) { return s.sub/*?sub*/; }
    String generic(List<String> items) { return items.get(0).toUp/*?toUp*/; }
    String lower(String s) { return s.toLo/*?toLo*/; }
    String localScope(String s) { return s.tri/*?tri*/; }
    Object collections() { return java.util.Collections.emp/*?emp*/; }
    Object optional() { return java.util.Optional.ofN/*?ofN*/; }
    Object comparable() { return Integer.com/*?com*/; }
    Object inherited() { return new java.util.ArrayList<String>().ind/*?ind*/; }
    java.util.function.ToIntFunction<String> methodRef() { return String::len/*?len*/; }
    Object pipe(Stream<String> stream) { return stream.ma/*?ma*/; }
    String local(Labels labels) { return labels.get/*?get*/; }
    Object flags() { return Integer.par/*?par*/; }
    Object self() { return this.gre/*?gre*/; }

    String green() { return ""; }
    int green(int n) { return n; }
    String grey() { return ""; }

    String renameTarget(int n) { return ""; }
    int reserved(int n) { return 1; }
    int overloaded(String s) { return s.length(); }

    static class Labels {
        String getTitle() { return ""; }
        String getDescription(int n) { return ""; }
        private int getId() { return 0; }
    }
}

class Scenarios<T extends CharSequence> {
    interface Metric {
        default int measure() {return 1;}
        default int measurement() {return 2;}
        static long measureAll() {return 0;}
    }
    static class Parent {
        protected String provideLabel() {return "";}
        String provideName() {return "";}
        private String provideKey() {return "";}
    }
    static class Child extends Parent implements Metric {
        int mine;
        static int mimics;
        String inherit(){return super.prov/*?inherited*/;}
        String privateMember(){return this.prov/*?private*/;}
        long defaults(){return this.measu/*?default*/;}
        int staticView(){return Child.mi/*?static*/;}
        int selected(){return this.mi/*?instance*/;}
    }
    enum Status { READY, READING, RESTING, DONE }
    sealed interface Expr permits Word, Scalar {}
    record Word(String spelling, int speed) implements Expr {}
    record Scalar(long size) implements Expr {}
    record Pair<A,B>(A first, B second) {}
    Object recordLabel(Word w){return w.sp/*?record*/;}
    Object recordGeneric(Pair<List<String>,Long> pair){return pair.first().get(0).str/*?recordType*/;}
    Object enumNames(){return Status.RE/*?enumConstants*/;}
    Object enumStatic(){return Status.val/*?enumMethods*/;}
    Object enumObject(Status status){return status.or/*?enumMember*/;}
    Object bound(T text){return text.ch/*?bound*/;}
    Object param(java.util.List<? extends Number> xs){return xs.get(0).int/*?wildcard*/;}
    Object matrix(String[][] table){return table[0].le/*?arrayLength*/;}
    Object arrays(int[] ns){return ns.cl/*?arrayClone*/;}
    Object arrayBase(long[] longs){return longs.to/*?arrayObject*/;}
    Object arrayAccess(String[] words){return words[0].toL/*?arrayElement*/;}
    Object cast(Object v) {return ((java.util.List<String>)v).str/*?cast*/;}
    Object conditional(boolean b,String old,String text){return (b?old:text).rep/*?conditional*/;}
    Object basic(String text){return text.lastI/*?overload*/;}
    Object stream(List<String> strings){return strings.stream().fi/*?stream*/;}
    Object map(Stream<String> strings){return strings.map(s -> s.toU/*?lambda*/);}
    Object mapBody(Stream<String> strings){return strings.map(s -> {return s.st/*?block*/;});}
    Object lengths(List<List<String>> xs){return xs.stream().flatMap(List::stream).map(text -> text.le/*?flatMap*/);}
    Object identity(List<String> xs){return xs.stream().map(String::trim).findFirst().or/*?optional*/;}
    Object nested(List<String> xs){return xs.iterator().ne/*?iterator*/;}
    Object collect(Stream<Integer> numbers){return numbers.reduce(0,Integer::su/*?reduce*/);}
    java.util.function.Function<String,Integer> parse(){return Integer::par/*?parse*/;}
    java.util.function.Predicate<String> blank(){return String::is/*?predicate*/;}
    java.util.function.Supplier<String> get(String s){return s::to/*?boundRef*/;}
    java.util.function.BiFunction<String,Integer,String> slice(){return String::su/*?unbound*/;}
    Object mapping(java.util.Map<String, String> labels){return labels.entrySet().iterator().next().ge/*?entry*/;}
    Object mapValue(java.util.Map<String, String> labels){return labels.computeIfAbsent("one", k -> k.su/*?mapKey*/);}
    Object optional(java.util.Optional<String> opt){return opt.orElse("").sta/*?optionalType*/;}
    Object factory(){return List.of("one").get(0).co/*?factory*/;}
    Object local() {var name = "sales";return name.toUpp/*?var*/;}
    Object pattern(Object input) {if(input instanceof Word word){return word.sp/*?pattern*/;}return null;}
    Object negative(Object input) {if(!(input instanceof String s))return null;return s.sta/*?earlyReturn*/;}
    Object match(Expr x){return switch (x){case Word w->w.sp/*?switchCase*/;case Scalar s->0;};}
    Object recordPattern(Expr x){if(x instanceof Word(String s,int n))return s.rep/*?recordPattern*/;return null;}
    Object mailbox() {return java.util.concurrent.CompletableFuture.completedFuture("one").then/*?future*/;}
    Object math(){return Math.ab/*?math*/;}
    Object sort(){return java.util.Comparator.com/*?comparator*/;}
    Object entry(){return java.util.Map.Entry.com/*?innerStatic*/;}
    Object direct(){return "text".co/*?literal*/;}
    Object literal(){return (1 + "text").toUp/*?concat*/;}
    Object literalClass(){return String.class.getDec/*?classLiteral*/;}
    Object builder(){return new StringBuilder().append("x").ins/*?builder*/;}
    Object iterable(java.util.Set<String> set){return set.re/*?set*/;}
    Object wild(List<?> xs){return xs.get(0).ha/*?unbounded*/;}
    Object clazz(Class<? extends Number> c) throws Exception {return c.getDeclaredConstructor().newInstance().fl/*?reflect*/;}
    Object chars(CharSequence text){return text.sub/*?chars*/;}
    Object jdk(String text){return text.split/*?java21*/;}
    Object peer(Completion.Labels labels){return labels.get/*?access*/;}
    Object types(){return java.time.LocalDate.no/*?localDate*/;}
    Object annotation(){return Deprecated.class.getA/*?annotation*/;}
    Object numbers(){return java.math.BigInteger.ONE.bi/*?constant*/;}
    Object primitiveCast(){return ((Integer)1).by/*?boxed*/;}
    Object thunk(){return java.util.function.Function.<String>identity().an/*?explicit*/;}
}


class MoreCompletions {
    Object empties() {return java.util.Collections.<String>emp/*?explicitEmpty*/;}
    Object pairMap() {return java.util.Collections.<String,List<Integer>>emp/*?explicitPair*/;}
    Object nonGeneric(String s) {return s.<Integer>sub/*?explicitNonGeneric*/;}
    Object selfArg() {return this.<String>ma/*?explicitSelf*/;}
    Object many(Stream<Integer> numbers){return numbers.<String>ma/*?explicitMap*/;}
    java.util.function.Function<String,List<String>> methodType(){return java.util.Collections::<String>sin/*?explicitRef*/;}
    java.util.function.Function<String,String> selfType(){return this::<String>ma/*?explicitSelfRef*/;}
    private String matchName;
    public <E> E matchArgument(E value) {return value;}
    public String matchText(String value) {return value;}
    public <N extends Number> N matchCount(N value) {return value;}
    public static <T> T matchAny(T value) {return value;}

    Object arrayMap(String[] s){return s.ma/*?arrayMap*/;}
    Object arrayFor(int[] ns){return ns.forE/*?arrayFor*/;}
    Object arrayList(int[] ns){return ns.to/*?intsTo*/;}
    Object arrObject(String[] a){return a.to/*?wordsTo*/;}
    Object arrayBool(boolean[] v){return v.to/*?boolTo*/;}
    Object arraySort(Object[] a){return a.so/*?arraySort*/;}
    Object arraySource(String[] a){return a.str/*?arrayStream*/;}
    Object arrayIndex(String[] a){return a.fi/*?arrayFind*/;}
    Object mapList(List<Integer> items){return items.ma/*?listMap*/;}
    Object collectList(List<String> labels){return labels.co/*?listCollect*/;}
    Object matchSet(java.util.Set<String> labels){return labels.an/*?setAny*/;}
    Object listFilter(java.util.Collection<String> a){return a.fil/*?collectionFilter*/;}
    Object labels(List<String> l){return l.to/*?listTo*/;}
    Object nested(java.util.Optional<String> value){return value.to/*?optionalTo*/;}
    Object mapKeys(java.util.Map<String, String> labels){return labels.ma/*?mapMap*/;}
    Object arrayCount(double[] ns){return ns.co/*?doubleCount*/;}
    Object boxedObject(Integer n){return n.com/*?integerCompare*/;}
    Object longArray(long[] ns){return ns.su/*?arraySum*/;}
    Object wildcardBound(List<? super String> xs){return xs.get(0).to/*?lowerBound*/;}
    Object typeBound(List<? extends Number> xs){return xs.get(0).intV/*?intValue*/;}
    <T extends Comparable<T> & CharSequence> Object compounded(T t){return t.co/*?intersect*/;}
    Object referenceList(List<String> words){return words::co/*?collectionRef*/;}
}


class Scope<TargetType extends Number> {
    static int uniqueStatic;
    static String uniqueString(){return "";}
    private final String uniqueText = "";
    String uniqueMember(){return "";}
    String unnecessary(){return "";}
    Object uniqueLocal(String uniqueParam) {
        String uniqueVariable = "a";
        if (uniqueParam.isEmpty()) { String uniqueHidden = ""; }
        return unique/*?locals*/;
    }
    static Object method() { return unique/*?statics*/; }
    Object names(TargetType payloadOne) {
        int payloadOther = 0;
        return payload/*?parameters*/;
    }
    Object outer() {
        class Sub {
            String uniqueExtra;
            Object child() { return unique/*?outer*/; }
        }
        return null;
    }
    static class Nested { Object child() {return unique/*?outerStatic*/;} }
    TargetTy/*?typeParameter*/ field;
    private static class NodeOfScope { NodeOfScope(int n) {} }
    Object node() {return new NodeOfS/*?localCtor*/;}
    String string() {return new StringBui/*?builderCtor*/;}
    List<Integer> assigned() {return new ArrayLi/*?arrayListCtor*/;}
    Object entry() {return java.util.Map.En/*?nestedType*/;}
    void decl(java.util.Map.En/*?nestedDecl*/ e) {}
    void number(java.math.BigDec/*?bigType*/ n) {}
    void imported(ArrayLi/*?arrayList*/ a) {}
    void path(java.util.concur/*?package*/.TimeUnit unit) {}
    void type(Class<? extends java.io.InputStr/*?inputBound*/> c) {}
    void functional(java.util.function.ToIntFu/*?interfaceType*/<String> f) {}
    java.util.List<String> values(){ return java.util.Arrays.asL/*?asList*/; }
    Object cls(){return Scope.cl/*?scopeClass*/;}
    Object str(){return String.cl/*?stringClass*/;}
    void object(Object x){ if(x instanceof Strin/*?patternType*/) {} }
    void annotation() {class Inner { @Overri/*?override*/ public String toString(){return "";} }}
    @Deprecat/*?deprecation*/ void old() {}
    @SuppressWar/*?warnings*/ void silence(){}
    void branches(Object v) {
        if(v instanceof String verifiedName){System.out.println(verified/*?patternLocal*/);}
        System.out.println(verified/*?patternOutside*/);
    }
    Object localLambda(List<String> strings) {
        return strings.stream().map(renamedValue->renamedV/*?lambdaLocal*/);
    }
    Object loop(List<String> strings) {
        for(String insideName:strings) {System.out.println(insideN/*?loopLocal*/);}
        return insideN/*?loopOutside*/;
    }
    Object nestedMethod(String optionLeft, String optionRight) {
        String optionFinal = option/*?initializer*/;
        return option/*?declared*/;
    }
    Object reference() {return java.util.stream.Collectors.join/*?staticMethod*/;}
    void recordType(Scenarios.Wo/*?sourceNestedType*/ w){}
    Object enumType(){return Scenarios.St/*?sourceNestedExpr*/;}
    Object localReference(java.util.Map.Entry<String,String> pair){return pair.get/*?nestedValue*/;}
    void strings(String s) { if(s==null) thr/*?throw*/; }
    int ret() { retu/*?return*/; }
    boolean is(Object o) {return o insta/*?instanceof*/;}
    Object nul() {return nul/*?null*/;}
    boolean yes() {return tru/*?true*/;}
    boolean no() {return fal/*?false*/;}
}

final class SmartValues {
    Object mapUnknown(java.util.Optional<String> input) {return input.map(String::/*~bareUnknown*/);}
    void inferred(java.util.List<String> values){var names = values.stream().map(String::/*~bareVar*/);}
    java.util.Comparator<String> order() {return java.util.Comparator.comparing(String::/*~bareComparable*/);}
    java.util.Comparator<String> orderSize() {return java.util.Comparator.comparingInt(String::/*~bareSize*/);}
    java.util.Optional<String> flatten(java.util.Optional<String> input) {return input.flatMap(String::/*~bareOptional*/);}
    java.util.stream.Stream<Integer> flattenStream(java.util.stream.Stream<String> input) {return input.flatMap(String::/*~bareFlat*/);}
    java.util.function.Function<Integer,String> intConvert(){return String::/*~bareInt*/;}
    java.util.function.Function<String,Boolean> stringToBool(){return String::/*~bareBool*/;}
    java.util.function.Consumer<String> discarded(){return String::/*~bareVoid*/;}
    String item(java.util.Optional<String> input){return input.map(String::/*~bareChain*/).orElse("");}
    java.util.stream.IntStream words(java.util.stream.Stream<String> input){return input.flatMapToInt(String::/*~bareFlatInt*/);}
    java.util.function.Function<String,CharSequence> chars(){return String::/*~bareSequence*/;}
    java.util.function.Function<String,Object> obj(){return String::/*~bareObject*/;}
    java.util.function.Function<String,String[]> split(){return String::/*~bareSplit*/;}
    java.util.function.Function<String,java.util.Optional<String>> describe(){return String::/*~bareDescribe*/;}
    void printAll(List<String> strings) {strings.forEach(this::/*~bareConsumer*/);}
    void log(String s){}
    int write(String s){ return 0; }
    void io(String s) throws java.io.IOException {}

    java.util.Optional<String> mapString(java.util.Optional<String> input) {return input.map(String::/*~bareMapString*/);}
    java.util.Optional<Integer> mapLength(java.util.Optional<String> input) {return input.map(String::/*~bareLength*/);}
    java.util.stream.Stream<Integer> lengths(java.util.stream.Stream<String> input) {return input.map(String::/*~bareMap*/);}
    java.util.stream.Stream<String> strings(java.util.stream.Stream<Integer> input) {return input.map(String::/*~bareConvert*/);}
    java.util.stream.Stream<String> filtered(java.util.stream.Stream<String> input) {return input.filter(String::/*~bareFilter*/);}
    int totalCount(List<String> labels) {return labels.stream().mapToInt(String::/*~bareMapInt*/).sum();}
    void consumeStrings(List<String> xs) {xs.forEach(System.out::/*~barePrint*/);}
    void consumeLength(java.util.function.ToIntFunction<String> length) {}
    void callLength(){consumeLength(String::/*~bareArgument*/);}
    String[] arrayOf(java.util.stream.Stream<String> s) {return s.toArray(String[]::/*~bareArray*/);}
    java.util.function.Function<String,Integer> lengthOf(){return String::/*~bareFn*/;}
    java.util.function.Predicate<String> testString(){return String::/*~barePredicate*/;}
    java.util.function.Supplier<String> valueOf(String s){return s::/*~bareSupplier*/;}
    java.util.function.Supplier<List<String>> makeList(){return java.util.ArrayList<String>::/*~bareNew*/;}

    <T> T takeValue() {return null;}
    <T extends Number> T takeNumeric() {return null;}
    <T> T takeOther(T t) {return t;}
    String takeString() {return "";}
    Integer takeCount() {return 1;}
    String takeField;
    List<String> witness() {return java.util.Collections.<String>emp/*~explicitList*/;}
    java.util.Map<String,List<Integer>> witness2() {return java.util.Collections.<String,List<Integer>>emp/*~explicitMap*/;}
    java.util.Optional<String> witness3() {return java.util.Optional.<String>em/*~explicitOptional*/;}
    String self1() {return this.<String>take/*~explicitOwn*/;}
    Integer self2() {return this.<Integer>take/*~explicitBound*/;}
    java.util.function.Supplier<String> witnessRef() {return this::<String>take/*~explicitSupplier*/;}
    java.util.function.Supplier<Integer> witnessInt() {return this::<Integer>take/*~explicitIntRef*/;}
    java.util.function.Function<String,List<String>> witnessFn() {return java.util.Collections::<String>sin/*~explicitGenericRef*/;}
    java.util.function.Supplier<List<String>> witnessGet() {return java.util.Collections::<String>emp/*~explicitListRef*/;}
    java.util.function.Function<String,String> witnessArg() {return this::<String>take/*~explicitParamRef*/;}
    java.util.function.Function<String,Integer> parseAgain() {return Integer::<Long>par/*~explicitParse*/;}

    static final class Box<T> {
        Integer pickCount;
        int pickLength() { return 1; }
        StringBuilder pickBuilder() { return new StringBuilder(); }
        T pickName() { return null; }
        T pickOther;
        boolean pickValid() { return true; }
        T[] pickArray() { return null; }
        List<T> pickList() { return null; }
        List<Integer> pickNumbers() { return null; }
    }

    String text(String s) { return s.sub/*~substring*/; }
    String first(Box<String> b) { return b.pick/*~stringResult*/; }
    int number(Box<String> b) { return b.pick/*~intResult*/; }
    boolean test(Box<String> b) { return b.pick/*~booleanResult*/; }
    CharSequence chars(Box<String> b) { return b.pick/*~interfaceResult*/; }
    List<String> names(Box<String> b) { return b.pick/*~listResult*/; }
    String[] array(Box<String> b) { return b.pick/*~arrayResult*/; }
    String selected(Box<String> b) { return b.pickValid() ? b.pick/*~conditional*/ : ""; }
    String left(Box<String> b) { String value = b.pick/*~initializerResult*/; return value; }
    void assign(Box<String> b) { String value; value = b.pick/*~assignment*/; }
    void cond(Box<String> b) { if (b.pick/*~ifTest*/) { } }
    boolean and(boolean flag, Box<String> b) { return flag && b.pick/*~booleanAnd*/; }
    void consume(String s) {}
    void call(Box<String> b) { consume(b.pick/*~callArgument*/); }
    java.util.function.Supplier<String> lambda(Box<String> b) { return () -> b.pick/*~lambdaBody*/; }
    String local(int entryCount, String entryName) { return entry/*~localString*/; }
    int localNumber(int entryCount, String entryName) { return entry/*~localNumber*/; }
    static String answerText() { return ""; }
    static int answerCount() { return 1; }
    String own() { return answer/*~ownMethod*/; }
    int index(int[] values, Box<String> b) {return values[b.pick/*~arrayIndex*/];}
    String of(String[] values) { return values[0].to/*~toString*/; }
    String get(java.util.Map.Entry<String, Integer> entry) { return entry.get/*~getKey*/; }
    java.util.function.Function<String,Integer> length() { return String::le/*~methodReference*/; }
    String inferred(Box<String> b) {
        var entryCount = 1;
        var entryName = b.pickName();
        return entry/*~varName*/;
    }
    List<String> create() {return new Arr/*~smartConstructor*/;}
    java.util.Set<String> set() {return new Hash/*~smartSet*/;}
    CharSequence make() {return new String/*~smartBuilder*/;}
    String inArray(Box<String> b) {return new String[] {b.pick/*~inArray*/}[0];}
    String cast(Box<String> b) {return (String)b.pick/*~castOperand*/;}
    int[] numbers(Box<String> b) {int[] v={b.pick/*~numbers*/}; return v;}
    boolean negate(Box<String> b) {return !b.pick/*~negate*/;}
    int conditionalTest(Box<String> b) {return b.pick/*~ternaryTest*/ ? 1 : 0;}
    void whileTest(Box<String> b) {while (b.pick/*~whileTest*/) {}}
    void doTest(Box<String> b) {do {} while(b.pick/*~doTest*/);}
    void forTest(Box<String> b) {for (;b.pick/*~forTest*/;) {}}
    void argument(int n, String s) {}
    void argument(String s, int n) {}
    void overload(Box<String> b) {argument(5,b.pick/*~overload*/);}
    void reverse(Box<String> b) {argument("",b.pick/*~reverse*/);}
    void many(String... args) {}
    void multiple(Box<String> b) {many("",b.pick/*~varargs*/);}
    void typed(List<String> strings, Box<String> b) {strings.add(b.pick/*~typedCall*/);}
    String choose(Box<String> b,int v) {return switch(v){case 0 -> b.pick/*~switchValue*/; default -> "";};}
    String nested(Box<String> b) {return switch(1){default -> {yield b.pick/*~yieldValue*/;}};}
    java.util.function.Supplier<String> inLambda(Box<String> b) {return () -> {return b.pick/*~lambdaReturn*/;};}
    java.util.function.Predicate<String> filter() { return String::is/*~functionTest*/; }
    java.util.function.Function<Box<String>,String> reference() { return Box<String>::pick/*~smartReference*/; }
    boolean[] flags(Box<String> b) {return new boolean[] {b.pick/*~flagArray*/};}
    String select(List<String> names) {return names.get/*~getOnList*/;}
    long widen(Box<String> b) {return b.pick/*~widen*/;}
    Integer boxed(Box<String> b) {return b.pick/*~boxed*/;}
    Number supertype(Box<String> b) {return b.pick/*~supertype*/;}
    List<? extends Number> created(Box<String> b) {return b.pick/*~wildcard*/;}
    String assigned = new Box<String>().pick/*~fieldAssignment*/;
    boolean compare(Box<String> b) {return b.pick/*~equalInt*/ == 3;}
    java.util.function.Function<String, String> fn(java.util.function.Supplier<String> s) {return it -> it.sub/*~lambdaSub*/;}
    static class RefBox<T> {
        T loadValue;
        T loadSingle() { return null; }
        T loadIndex(int n) { return null; }
        T loadWide(long n) { return null; }
        T loadKey(String s) { return null; }
        boolean loadValid() { return true; }
        void loadClear() { }
        static String loadExample() { return ""; }
        static String loadStatic(RefBox<String> box) { return ""; }
        static <E> E loadId(E value) { return value; }
    }
    java.util.function.Supplier<String> refZero(RefBox<String> b) { return b::load/*~refZero*/; }
    java.util.function.IntFunction<String> refInt(RefBox<String> b) { return b::load/*~refInt*/; }
    java.util.function.Function<Integer,String> refBoxed(RefBox<String> b) { return b::load/*~refBoxed*/; }
    java.util.function.Function<String,String> refKey(RefBox<String> b) { return b::load/*~refKey*/; }
    java.util.function.Function<String,String> refStatic() { return RefBox::load/*~refStatic*/; }
    java.util.function.Function<RefBox<String>,String> refUnbound() { return RefBox::load/*~refUnbound*/; }
    java.util.function.BiFunction<RefBox<String>,Integer,String> refUnboundIndex() { return RefBox<String>::load/*~refUnboundIndex*/; }
    Runnable refAction(RefBox<String> b) { return b::load/*~refAction*/; }
    java.util.function.Consumer<RefBox<String>> refConsumer() { return RefBox::load/*~refConsumer*/; }
    java.util.function.Function<String,List<String>> refSingleton() { return java.util.Collections::sin/*~refSingleton*/; }
    java.util.function.BiFunction<String,Integer,String> refSlice() { return String::sub/*~refSlice*/; }
    java.util.function.Function<String,Integer> refInteger() { return Integer::par/*~refInteger*/; }
    java.util.function.Supplier<List<String>> refList() { return java.util.ArrayList::ne/*~refList*/; }
    java.util.function.IntFunction<List<String>> refCapacity() { return java.util.ArrayList<String>::ne/*~refCapacity*/; }
    java.util.function.IntFunction<String[]> refArray() { return String[]::ne/*~refArray*/; }
    java.util.function.Supplier<RefBox<String>> refImplicit() { return RefBox<String>::ne/*~refImplicit*/; }
    String openFile() throws java.io.IOException { return ""; }
    String openText() { return ""; }
    String openUnchecked() throws IllegalArgumentException { return ""; }
    java.util.function.Supplier<String> refSafe() {return this::open/*~refSafe*/;}
    java.util.concurrent.Callable<String> refThrowing() {return this::open/*~refThrowing*/;}
    java.util.function.IntFunction<String> refPrimitive() {return Integer::toS/*~refPrimitive*/;}
    java.util.function.Consumer<String> refOverloads() {return System.out::print/*~refOverloads*/;}
    java.util.function.Function<String,String> refTrim() {return String::tri/*~refTrim*/;}
    java.util.function.BiFunction<List<String>,Integer,String> refListItem() {return List::ge/*~refListItem*/;}
    java.util.function.Supplier<String> refReceiver(String x) {return x::str/*~refReceiver*/;}
}

interface Loader<T> {
    T readValue(String key) throws java.io.IOException;
    default void resetCache() {}
    default String refreshAll(int limit) {return "";}
}
abstract class HandlerBase {
    public abstract int computeTotal(int first, int second);
    protected String storeValue(String text) {return text;}
    final void finalOperation() {}
    private void privateOperation() {}
    static String staticOperation() {return "";}
}
abstract class Read extends HandlerBase implements Loader<String> {
    readVa/*%implementGeneric*/
}
abstract class AnnotatedRead implements Loader<Long> {
    @Override
    readVa/*%annotatedGeneric*/
}
abstract class PublicRead implements Loader<Long> {
    public readVa/*%publicGeneric*/
}
abstract class OverrideDefault implements Loader<Long> {
    resetCa/*%overrideDefault*/
}
abstract class Extend extends HandlerBase {
    storeVa/*%overrideParent*/
}
abstract class Own extends HandlerBase {
    compu/*%implementParent*/
}
abstract class RunnableTask implements Runnable {
    run/*%implementRunnable*/
}
class Hash {
    hashCo/*%overrideHash*/
}
class Describe {
    toStr/*%overrideToString*/
}
class Compare implements Comparable<Compare> {
    compareT/*%implementComparison*/
}
abstract class Forbidden extends HandlerBase {
    finalOpe/*%skipFinal*/
}
class Getters {
    private int size;
    private static String label;
    getSi/*%generateGetter*/
}
class Setters {
    private String title;
    setTi/*%generateSetter*/
}
class Wire {
    void send(String text) {}
    void send(int code) {}
}
class Connection extends Wire {
    sen/*%overrideOverloaded*/
}
class Partial extends Wire {
    void send(int code) {}
    sen/*%overrideOneLeft*/
}
class Existing extends HandlerBase {
    public int computeTotal(int first, int second) {return 1;}
    compu/*%skipDeclared*/
}
class ParentSetter {
    private final String base = "";
    setBa/*%skipFinalSetter*/
}
class Flag {
    private boolean started;
    isSta/*%generateBooleanGetter*/
}
abstract class Bean {
    abstract <U extends Number> U convertValue(U value);
}
class BeanImpl extends Bean {
    convertV/*%implementBound*/
}
class Vararg {
    protected void printFiles(String... names) {}
}
class Batch extends Vararg {
    printF/*%overrideVarargs*/
}
class Disabled {
    private String item;
    private void getItem() {}
    getIt/*%skipExistingGetter*/
}
class Inherited {
    private void encryptLocal(){}
    static void enablePlugin(){}
}
class NoPrivate extends Inherited {
    encryptL/*%skipPrivate*/
}
class NoStatic extends Inherited {
    enableP/*%skipStatic*/
}

enum Priority {
    NEXT, NORMAL, NOW, LATER, LAST;
    static final Priority NONE = LAST;
}
@interface Options {
    Priority value() default Priority.LAST;
    Priority[] otherwise() default {};
    boolean overwrite() default false;
}
class EnumSites {
    enum Edge { TOP, TAIL }
    Priority field = N/*!enumField*/;
    Priority any() { return /*!enumBlank*/; }
    Edge nested() { return T/*!enumInner*/; }
    java.time.DayOfWeek day() { return F/*!enumDay*/; }
    boolean is(Priority p) { return p == N/*!enumEqual*/; }
    Priority blank = /*!enumBlankField*/;
    Priority conditional(boolean b) { return b ? L/*!enumThen*/ : Priority.NEXT; }
    Priority test(Priority p) { return p == null ? Priority.NOW : L/*!enumElse*/; }
    void call() { set(/*!enumEmptyArgument*/); }
    void set(Priority p) {}
    void pass() { set(L/*!enumArg*/); }
    void local(Priority p) { p = L/*!enumAssign*/; }
    Priority[] array() { return new Priority[]{ N/*!enumArray*/ }; }
    int first(Priority p) {
        switch (p) {
            case NORMAL: return 1;
            case N/*^caseSome*/: return 2;
            default: return 3;
        }
    }
    int middle(Priority p) {
        switch (p) {
            case N/*!caseSmart*/: return 1;
            case NEXT: return 2;
            default: return 3;
        }
    }
    int day(java.time.DayOfWeek d) {
        switch (d) {
            case MONDAY: return 1;
            case T/*^caseJdk*/: return 2;
            default: return 3;
        }
    }
    int blank(Priority p) {
        switch (p) {
            case NORMAL: return 1;
            case /*^caseEmpty*/: return 2;
            default: return 3;
        }
    }
    int nested(Edge e) {
        switch (e) {
            case T/*^caseNested*/: return 1;
            default: return 2;
        }
    }
    @Deprecated(s/*+annoSince*/) int old;
    @Deprecated(since = "1", f/*+annoRemoval*/) int other;
    @Options(o/*+annoMany*/) int many;
    @Options(overwrite = false, o/*+annoExcept*/) int skip;
    @Options(value = N/*!annoName*/) int named;
    @Options(N/*!annoValue*/) int single;
    @Options(otherwise = { Priority.NEXT, L/*!annoArray*/ }) int array;
    @Options(overwrite = true, v/*+annoValueName*/) int valueName;
    @Options(otherwise = L/*!annoScalar*/) int scalar;
    @java.lang.annotation.Target({T/*!annoTarget*/})
    @java.lang.annotation.Retention(value = R/*!annoRetention*/)
    @interface Demo {}
    Priority from(java.util.List<Priority> items) {
        return items.isEmpty() ? N/*!enumList*/ : items.get(0);
    }
    int nestedSwitch(Priority p, Priority other) {
        switch (p) {
            case NORMAL:
                switch (other) {
                    case NEXT: return 1;
                    case N/*^caseInner*/: return 2;
                    default: return 3;
                }
            case N/*^caseOuter*/: return 4;
            default: return 5;
        }
    }
    int grouped(java.time.DayOfWeek d) {
        switch (d) {
            case TUESDAY:
            case T/*^caseGrouped*/: return 1;
            default: return 2;
        }
    }
}
class EnumRules {
    int another(Priority p) {
        return switch (p) {
            case NEXT, /*^caseEmptyComma*/ -> 1;
            case NOW -> 2;
            default -> 3;
        };
    }
    int order(Priority p) {
        return switch (p) {
            case NEXT, N/*^caseCompound*/ -> 1;
            case NOW -> 2;
            default -> 3;
        };
    }
    int first(List<Priority> items) {
        return switch (items.get(0)) {
            case L/*^caseGeneric*/ -> 1;
            default -> 2;
        };
    }
    int qualified(Priority p) {
        return switch (p) {
            case NEXT -> 1;
            case Priority.N/*^caseQualified*/ -> 2;
            default -> 3;
        };
    }
    int current(Priority p) {
        return switch (p) {
            case Priority.LAST -> 1;
            case L/*^caseExcluded*/ -> 2;
            default -> 3;
        };
    }
}
