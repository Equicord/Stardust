use crate::{Error, Sandbox, Value};
use std::{cell::RefCell, rc::Rc};

pub struct Storage(Rc<RefCell<String>>);

impl Storage {
    pub fn install(vm: &mut Sandbox, initial: String, max_bytes: usize) -> Result<Self, Error> {
        Self::register(vm, initial, max_bytes, "readStorage", "writeStorage")
    }

    pub fn install_data_store(
        vm: &mut Sandbox,
        initial: String,
        max_bytes: usize,
    ) -> Result<Self, Error> {
        if !matches!(
            serde_json::from_str::<serde_json::Value>(&initial),
            Ok(serde_json::Value::Object(_))
        ) {
            return Err(Error::Host(
                "expected a JSON object for the data store".into(),
            ));
        }
        Self::register(vm, initial, max_bytes, "readDataStore", "writeDataStore")
    }

    fn register(
        vm: &mut Sandbox,
        initial: String,
        max_bytes: usize,
        read: &'static str,
        write: &'static str,
    ) -> Result<Self, Error> {
        if initial.len() > max_bytes {
            return Err(Error::Host("storage quota exceeded".into()));
        }
        let data = Rc::new(RefCell::new(initial));
        let reader = data.clone();
        vm.register(&format!("host.{read}"), move |args: &[Value]| {
            if !args.is_empty() {
                return Err(Error::Host(format!("expected {read}()")));
            }
            Ok(Value::String(reader.borrow().clone()))
        })?;
        let writer = data.clone();
        vm.register(&format!("host.{write}"), move |args: &[Value]| {
            let [Value::String(json)] = args else {
                return Err(Error::Host(format!("expected {write}(json)")));
            };
            if json.len() > max_bytes {
                return Err(Error::Host("storage quota exceeded".into()));
            }
            if write == "writeDataStore"
                && !matches!(
                    serde_json::from_str::<serde_json::Value>(json),
                    Ok(serde_json::Value::Object(_))
                )
            {
                return Err(Error::Host(
                    "expected a JSON object for the data store".into(),
                ));
            }
            writer.replace(json.clone());
            Ok(Value::Undefined)
        })?;
        Ok(Self(data))
    }

    pub fn snapshot(&self) -> String {
        self.0.borrow().clone()
    }
}
