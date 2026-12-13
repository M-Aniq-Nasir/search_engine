use std::{cell::Cell, rc::Rc};
use wasm_bindgen::{prelude::*, JsCast};
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::*;

fn listen(target: &EventTarget, name: &str, f: impl FnMut(Event) + 'static) -> Result<(), JsValue> {
    let c = Closure::<dyn FnMut(Event)>::new(f);
    target.add_event_listener_with_callback(name, c.as_ref().unchecked_ref())?;
    c.forget(); // lives as long as the page
    Ok(())
}

async fn fetch(q: String) -> Result<js_sys::Array, JsValue> {
    let url = format!("/suggest?q={}", String::from(js_sys::encode_uri_component(&q)));
    let res: Response = JsFuture::from(window().unwrap().fetch_with_str(&url)).await?.dyn_into()?;
    JsFuture::from(res.json()?).await?.dyn_into()
}

#[wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    let doc = window().unwrap().document().unwrap();
    let (Some(input), Some(list), Some(form)) =
        (doc.get_element_by_id("q"), doc.get_element_by_id("s"), doc.get_element_by_id("f"))
    else {
        return Ok(());
    };
    let input: HtmlInputElement = input.dyn_into()?;
    let form: HtmlFormElement = form.dyn_into()?;
    let seq = Rc::new(Cell::new(0u32)); // drops out-of-date replies
    let sel = Rc::new(Cell::new(-1i32));

    {
        let (inp, list, seq, sel) = (input.clone(), list.clone(), seq.clone(), sel.clone());
        listen(&input, "input", move |_| {
            let id = seq.get() + 1;
            seq.set(id);
            let (q, list, doc, seq, sel) = (inp.value(), list.clone(), doc.clone(), seq.clone(), sel.clone());
            spawn_local(async move {
                let Ok(items) = fetch(q).await else { return };
                if seq.get() != id {
                    return;
                }
                list.set_inner_html("");
                sel.set(-1);
                for s in items.iter().filter_map(|v| v.as_string()) {
                    let row = doc.create_element("div").unwrap();
                    row.set_text_content(Some(&s));
                    let _ = list.append_child(&row);
                }
                let _ = list.toggle_attribute_with_force("hidden", items.length() == 0);
            });
        })?;
    }
    {
        let (inp, list) = (input.clone(), list.clone());
        listen(&input, "keydown", move |e| {
            let key = e.unchecked_ref::<KeyboardEvent>().key();
            let rows = list.children();
            let n = rows.length() as i32;
            if key == "Escape" {
                let _ = list.set_attribute("hidden", "");
            } else if n > 0 && (key == "ArrowDown" || key == "ArrowUp") {
                e.prevent_default();
                let i = match (key.as_str(), sel.get()) {
                    ("ArrowDown", i) => (i + 1) % n,
                    (_, i) if i <= 0 => n - 1,
                    (_, i) => i - 1,
                };
                sel.set(i);
                for j in 0..n {
                    let row = rows.item(j as u32).unwrap();
                    row.set_class_name(if i == j { "on" } else { "" });
                    if i == j {
                        inp.set_value(&row.text_content().unwrap_or_default());
                    }
                }
            }
        })?;
    }
    {
        let inp = input.clone();
        // mousedown fires before the input loses focus
        listen(&list, "mousedown", move |e| {
            e.prevent_default();
            if let Some(row) = e.target().and_then(|t| t.dyn_into::<Element>().ok()) {
                inp.set_value(&row.text_content().unwrap_or_default());
                let _ = form.submit();
            }
        })?;
    }
    listen(&input, "blur", move |_| {
        seq.set(seq.get() + 1);
        let _ = list.set_attribute("hidden", "");
    })
}
