package sample;

import java.io.*;

public final class Serialization implements Serializable {
    private static final long serialVersionUID = 1L;
    private static final ObjectStreamField[] serialPersistentFields = {};
    private transient String text;
    Serialization(String value) { text = value; }
    String value() { return text; }
    private void writeObject(ObjectOutputStream stream) throws IOException {
        stream.writeUTF(text);
    }
    private void readObject(ObjectInputStream stream) throws IOException {
        text = stream.readUTF();
    }
    private void readObjectNoData() throws ObjectStreamException {
        throw new InvalidObjectException("Missing data");
    }
    private Object writeReplace() { return this; }
    private Object readResolve() { return this; }

    static class Inherited extends RuntimeException {
        static final long serialVersionUID = 2L;
        public Object readResolve() throws ObjectStreamException { return this; }
    }
    static class Annotated implements Serializable {
        @Serial private static final long serialVersionUID = 1;
        @java.io.Serial private Object writeReplace() { return this; }
    }
    static class Plain {
        private static final long serialVersionUID = 1;
        Object readResolve() { return this; }
    }
    static class Bad implements Serializable {
        private static final int serialVersionUID = 1;
        private static final Object[] serialPersistentFields = {};
        public void readObject(ObjectInputStream stream) {}
        private static void writeObject(ObjectOutputStream stream) {}
        private int readObjectNoData() { return 1; }
        private String writeReplace() { return "other"; }
        private static Object readResolve() { return null; }
    }
    static class Mismatch implements Serializable {
        private long serialVersionUID;
        private ObjectStreamField[] serialPersistentFields;
        private void readObject(InputStream stream) {}
        private void writeObject(ObjectOutput out) {}
        public void readObjectNoData() {}
        private Object readResolve(int parameter) { return this; }
    }
    static abstract class External implements Externalizable {
        private static final long serialVersionUID = 2L;
        private static final ObjectStreamField[] serialPersistentFields = {};
        private void readObject(ObjectInputStream in) {}
        private void readObjectNoData() {}
        private void writeObject(ObjectOutputStream out) {}
        protected Object writeReplace() { return this; }
        public Object readResolve() { return this; }
    }
    enum Choice {
        A;
        private static final long serialVersionUID = 3;
        private void readObject(ObjectInputStream in) {}
        private Object readResolve() { return this; }
    }
    record Data(String name) implements Serializable {
        private static final long serialVersionUID = 5L;
        private static final ObjectStreamField[] serialPersistentFields = {};
        private void readObject(ObjectInputStream in) {}
        private void writeObject(ObjectOutputStream out) {}
        private Object readResolve() { return this; }
    }
    interface Kind extends Serializable {
        long serialVersionUID = 4;
        default Object readResolve() { return this; }
    }
    @SuppressWarnings("MissingSerialAnnotation")
    static class Muted implements Serializable {
        private static final long serialVersionUID = 6;
    }
    static class Hidden implements Serializable {
        @interface Serial {}
        @Serial private static final long serialVersionUID = 7L;
    }
    static class Compound implements Serializable {
        private static final long OTHER = 0, serialVersionUID = 1;
    }
}
