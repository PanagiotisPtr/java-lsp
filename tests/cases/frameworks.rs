use super::*;

#[test]
fn spring_ignores_unrelated_annotations_and_shadowed_beans() {
    let source = r#"
import org.springframework.stereotype.Service;
import org.springframework.beans.factory.annotation.*;
interface Port {}
@Service("west") class West implements Port {}
@Service("east") class East implements Port {}
class Person {
    @Autowired @Qualifier("west") Port channel;
    @Autowired Port any;
}
class Other {
    void getBean(String name) {}
    void use(){ this.getBean("west"); }
}
"#;
    let mut c = Client::start(Value::Null, Value::Null);
    c.open(J, source);
    c.ready();
    let request = at(J, source, "channel;");
    let item = c.call("javaLsp/beans", request.clone());
    assert_eq!(item["status"], "unique", "{item}");
    assert_eq!(item["targets"][0]["names"][0], "west");
    assert_eq!(
        c.call("textDocument/definition", request.clone())["range"]["start"],
        pos(source, "West implements")
    );
    assert_eq!(
        c.call("javaLsp/beans", at(J, source, "any;"))["status"],
        "ambiguous"
    );
    let mut p = at(J, source, "west\") Port");
    p["newName"] = json!("new-id");
    let edits = c.call("textDocument/rename", p);
    let list = &edits["documentChanges"][0]["edits"];
    let result = apply(source, list);
    assert_eq!(result.matches("new-id").count(), 2);
    assert!(result.contains("this.getBean(\"west\")"));
    c.change(J,2,json!([{"text":source.replace("org.springframework.stereotype.Service","com.example.Service")}]));
    assert_eq!(c.call("javaLsp/beans", request)["status"], "unresolved");
    c.shutdown();
}
