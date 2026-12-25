package sample;

import java.util.List;

class TemplateCases {
    void basic(boolean flag, Boolean boxed, String name, int count, int[] numbers, List<String> users,
               String[] words, java.util.stream.Stream<Integer> stream, Runnable task, Exception problem) {
        flag/*+primitiveFlag*/;
        boxed/*+boxedFlag*/;
        name/*+nameText*/;
        count/*+intCount*/;
        numbers/*+ints*/;
        users/*+typedList*/;
        words/*+strings*/;
        stream/*+stream*/;
        task/*+object*/;
        problem/*+checked*/;
        name.trim()/*+trim*/;
        (flag && !name.isEmpty())/*+condition*/;
        task.run()/*+noValue*/;
        users.get(0)/*+first*/;
        java.util.Optional.of(name)/*+maybe*/;
        users.stream().map(String::trim).toList()/*+chain*/;
    }
    boolean test(boolean flag) {return flag/*+inReturn*/;}
    int size(String text) {return text.length()/*+inIntReturn*/;}
    String trim(String text) {return text.trim()/*+inStringReturn*/;}
    void context(String name, int[] numbers, List<String> users) {
        consume("abc"/*+argument*/);
        /*@methodBody*/
    }
    void consume(Object arg) {}
    /*@classBody*/
}
