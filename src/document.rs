pub struct Document {
    id: String,
    url: String,
    title: String,
    body: String,
}

implement Document {
    pub fn new(id: String, url: String, title: String, body: String) -> Self {
        Document { id, url, title, body }
    }

    pub fn get_id(&self) -> &str {
        &self.id
    }

    pub fn get_url(&self) -> &str {
        &self.url
    }

    pub fn get_title(&self) -> &str {
        &self.title
    }

    pub fn get_body(&self) -> &str {
        &self.body
    }
}