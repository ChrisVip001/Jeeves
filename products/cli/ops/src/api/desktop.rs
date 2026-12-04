//! Authenticated cockpit adapters for task-scoped, operator-selected windows.
use jeeves_protocol::*;
rpc_handlers! {
    status(Query<TaskGetParams>) => DESKTOP_STATUS: DesktopStatus;
    select(Json<TaskGetParams>) => DESKTOP_SELECT: DesktopObservation;
    observe(Json<TaskGetParams>) => DESKTOP_OBSERVE: DesktopObservation;
    act(Json<DesktopActParams>) => DESKTOP_ACT: DesktopObservation;
    takeover(Json<TaskGetParams>) => DESKTOP_TAKEOVER: DesktopStatus;
    model(Json<DesktopModelParams>) => DESKTOP_MODEL: DesktopStatus;
    frame(Json<DesktopFrameParams>) => DESKTOP_FRAME: DesktopFrame;
    share(Json<DesktopShareParams>) => DESKTOP_SHARE: DesktopAdvice;
}
