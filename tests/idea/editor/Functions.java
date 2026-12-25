package sample;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Optional;
import java.util.function.*;

class Parent {
    String format(String input) {return "<"+input+">";}
}

final class Functions extends Parent {
    static int created, writes;
    final int scale;
    Functions(int scale) {this.scale=scale;}
    static Functions next() {return new Functions(++created);}
    int times(int count) {return count * scale;}
    static String join(String... parts) {return String.join(":",parts);}
    static void print(String value) {writes+=value.length();}
    static <T> T choose(T value) {return value;}
    interface Factory {Functions make(int size);}

    Function<String,Integer> parse() {return s -> Integer.parseInt(s);}
    Function<String,Integer> refParse() {return Integer::parseInt;}
    Function<String,String> trim() {return s -> s.trim();}
    Function<String,String> refTrim() {return String::trim;}
    BiFunction<String,Integer,String> slice() {return (s,i) -> s.substring(i);}
    BiFunction<String,Integer,String> refSlice() {return String::substring;}
    IntUnaryOperator multiply() {return count -> times(count);}
    IntUnaryOperator refMultiply() {return this::times;}
    ToIntBiFunction<Functions,Integer> unbound() {return (x,n) -> x.times(n);}
    ToIntBiFunction<Functions,Integer> refUnbound() {return Functions::times;}
    Supplier<List<String>> makeList(){return () -> new ArrayList<>();}
    Supplier<List<String>> refList(){return ArrayList::new;}
    Factory ctor(){return n -> new Functions(n);}
    Factory refCtor(){return Functions::new;}
    IntFunction<String[][]> table(){return n -> new String[n][];}
    IntFunction<String[][]> refTable(){return String[][]::new;}
    IntFunction<int[]> vector(){return n -> new int[n];}
    IntFunction<int[]> refVector(){return int[]::new;}
    Consumer<String> consume(){return item -> { print(item); };}
    Consumer<String> refConsume(){return Functions::print;}
    BiFunction<String,String,String> vararg(){return (a,b) -> join(a,b);}
    BiFunction<String,String,String> refVararg(){return Functions::join;}
    Function<String[],String> passArray(){return args -> join(args);}
    Function<String[],String> refArray(){return Functions::join;}
    Function<String,String> generic(){return v -> Functions.<String>choose(v);}
    Function<String,String> refGeneric(){return Functions::<String>choose;}
    Function<String,String> inherit(){return s -> super.format(s);}
    Function<String,String> refInherit(){return super::format;}
    Function<String,String> block(){return (String v) -> {return (v.trim());};}
    BiFunction<List<String>,Integer,String> index(){return (xs,n) -> xs.get(n);}
    BiFunction<List<String>,Integer,String> refIndex(){return List<String>::get;}
    IntUnaryOperator refBound(){return next()::times;}
    IntUnaryOperator refNullable(Functions f){return f::times;}
    IntUnaryOperator refLocal(Functions f){IntUnaryOperator call=f::times; return call;}
    IntUnaryOperator refConflict(int receiver,int count){return next()::times;}
    Optional<Integer> mapped(String value){return Optional.of(value).map(s -> s.length());}
    Optional<Integer> refMapped(String value){return Optional.of(value).map(String::length);}
    int sum(String v){return Arrays.stream(v.split(",")).mapToInt(s -> Integer.parseInt(s)).sum();}
    int refSum(String v){return Arrays.stream(v.split(",")).mapToInt(Integer::parseInt).sum();}
    IntUnaryOperator delayed() {return n -> next().times(n);}
    IntUnaryOperator nullable(Functions f) {return n -> f.times(n);}
    IntUnaryOperator calculation(){return count -> times(count+1);}
    BiFunction<String,String,String> reverse(){return (a,b) -> join(b,a);}
    Consumer<String> extra(){return s -> { print(s); print(s); };}
    IntUnaryOperator comment(){return n -> times(/* keep */ n);}
    IntUnaryOperator commentedRef(){return this::/* keep */times;}
    IntUnaryOperator conditional(boolean ok){return ok ? next()::times : this::times;}
}
