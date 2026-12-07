//! The room's blob store (craft_office lane K3) over the page's `fetch`: the browser's
//! [`deckcraft_live::blob::BlobClient`]. As PdfCraft's `WebBlobs` (lane P1).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use deckcraft_live::blob::{BlobClient, BlobDone, BlobError, BlobRoutes, check_put, status_error};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

/// K3's routes over the page's `fetch`.
pub struct WebBlobs {
    routes: Rc<RefCell<BlobRoutes>>,
    done: Rc<RefCell<Vec<BlobDone>>>,
}

impl WebBlobs {
    #[must_use]
    pub fn new(routes: BlobRoutes) -> WebBlobs {
        WebBlobs { routes: Rc::new(RefCell::new(routes)), done: Rc::default() }
    }
}

fn js_err(e: JsValue) -> BlobError {
    BlobError::Failed(e.as_string().unwrap_or_else(|| "fetch failed".to_owned()))
}

async fn send(url: String, auth: String, body: Option<Arc<Vec<u8>>>) -> Result<(u16, Vec<u8>), BlobError> {
    let init = web_sys::RequestInit::new();
    init.set_method(if body.is_some() { "PUT" } else { "GET" });
    init.set_credentials(web_sys::RequestCredentials::Omit);
    // The request carries the ticket: never follow a redirect with it (the fetch fails instead).
    init.set_redirect(web_sys::RequestRedirect::Error);
    let headers = web_sys::Headers::new().map_err(js_err)?;
    headers.set("Authorization", &auth).map_err(js_err)?;
    if let Some(b) = &body {
        headers.set("Content-Type", "application/octet-stream").map_err(js_err)?;
        let arr = js_sys::Uint8Array::from(&b[..]);
        init.set_body(&arr.into());
    }
    init.set_headers(&headers.into());
    let req = web_sys::Request::new_with_str_and_init(&url, &init).map_err(js_err)?;
    let window = web_sys::window().ok_or_else(|| BlobError::Failed("no window".into()))?;
    let resp: web_sys::Response = JsFuture::from(window.fetch_with_request(&req)).await.map_err(js_err)?.dyn_into().map_err(js_err)?;
    let status = resp.status();
    let buf = JsFuture::from(resp.array_buffer().map_err(js_err)?).await.map_err(js_err)?;
    Ok((status, js_sys::Uint8Array::new(&buf).to_vec()))
}

impl BlobClient for WebBlobs {
    fn put(&mut self, sha256: &str, bytes: Arc<Vec<u8>>) {
        let (sha256, routes, done) = (sha256.to_owned(), self.routes.borrow().clone(), self.done.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let size = bytes.len();
            let result = match send(routes.put_url(), routes.auth(), Some(bytes)).await {
                Ok((200 | 201, b)) => check_put(&sha256, size, &b),
                Ok((status, b)) => Err(status_error(status, &b)),
                Err(e) => Err(e),
            };
            done.borrow_mut().push(BlobDone::Put { sha256, result });
        });
    }

    fn get(&mut self, sha256: &str) {
        let (sha256, routes, done) = (sha256.to_owned(), self.routes.borrow().clone(), self.done.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let result = match send(routes.get_url(&sha256), routes.auth(), None).await {
                Ok((200, b)) => Ok(b),
                Ok((status, b)) => Err(status_error(status, &b)),
                Err(e) => Err(e),
            };
            done.borrow_mut().push(BlobDone::Got { sha256, result });
        });
    }

    fn poll(&mut self) -> Vec<BlobDone> {
        std::mem::take(&mut *self.done.borrow_mut())
    }

    fn set_ticket(&mut self, ticket: &str) {
        let r = self.routes.borrow().renewed(ticket);
        *self.routes.borrow_mut() = r;
    }
}
