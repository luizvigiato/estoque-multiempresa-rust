use app::AppWindow;
use slint::ComponentHandle;

fn main() -> Result<(), slint::PlatformError> {
    AppWindow::new()?.run()
}
