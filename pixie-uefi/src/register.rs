use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::net::SocketAddrV4;

use futures::future::{Either, select};
use pixie_shared::{HINT_PORT, HintPacket, RegistrationInfo, TcpRequest, UnitStats};
use uefi::proto::console::text::{Color, Key, ScanCode};

use crate::os::error::{Error, Result};
use crate::os::net::{ETH_PACKET_SIZE, TcpStream, UdpSocket};
use crate::os::ui::DrawArea;
use crate::os::{input, ui};

#[derive(Debug, Default)]
struct Data {
    station: RegistrationInfo,
    groups: BTreeMap<u8, String>,
    selected: usize,
}

pub async fn register(server_addr: SocketAddrV4) -> Result<()> {
    let data = Rc::new(RefCell::new(Data::default()));
    let data2 = data.clone();

    let draw_content = move |draw_area: &mut DrawArea| {
        draw_area.clear();
        let data2 = data2.borrow();
        let fg = |i| {
            if data2.selected == i {
                Color::Yellow
            } else {
                Color::White
            }
        };
        let group_name = data2
            .groups
            .get(&data2.station.group)
            .map(String::as_str)
            .unwrap_or("?");
        draw_area.write_with_color(&format!("Group:  {group_name}\n"), fg(0), Color::Black);
        draw_area.write_with_color(
            &format!("Row:    {}\n", data2.station.row),
            fg(1),
            Color::Black,
        );
        draw_area.write_with_color(
            &format!("Column: {}\n", data2.station.col),
            fg(2),
            Color::Black,
        );
        draw_area.write_with_color(
            &format!("Image:  {}\n", data2.station.image),
            fg(3),
            Color::Black,
        );
    };

    let udp = UdpSocket::bind(Some(HINT_PORT)).await?;
    let mut buf = [0; ETH_PACKET_SIZE];

    let mut hint = true;
    let mut images = Vec::new();

    ui::update_content(&draw_content);
    ui::flush();

    loop {
        let key = if hint {
            loop {
                let recv = Box::pin(udp.recv_from(&mut buf));
                let key = Box::pin(input::read_key());
                match select(recv, key).await {
                    Either::Left(((buf, _), _)) => {
                        let hint: HintPacket = postcard::from_bytes(buf)?;
                        {
                            let mut data = data.borrow_mut();
                            data.station = hint.station;
                            data.groups = hint.groups;
                        }
                        images = hint.images;
                        ui::update_content(&draw_content);
                        ui::flush();
                    }
                    Either::Right((key, _)) => {
                        hint = false;
                        break key?;
                    }
                }
            }
        } else {
            input::read_key().await?
        };

        if key == Key::Special(ScanCode::DOWN) {
            let mut data = data.borrow_mut();
            data.selected = (data.selected + 1).min(3);
        }
        if key == Key::Special(ScanCode::UP) {
            let mut data = data.borrow_mut();
            data.selected = data.selected.saturating_sub(1);
        }
        if key == Key::Special(ScanCode::LEFT) {
            let mut data = data.borrow_mut();
            match data.selected {
                0 => {
                    data.station.group = *data
                        .groups
                        .keys()
                        .rev()
                        .cycle()
                        .skip_while(|g| **g != data.station.group)
                        .nth(1)
                        .ok_or(Error::msg("Invalid group"))?;
                }
                1 => data.station.row = data.station.row.wrapping_sub(1),
                2 => data.station.col = data.station.col.wrapping_sub(1),
                3 => {
                    data.station.image = images[(images
                        .iter()
                        .position(|x| x == &data.station.image)
                        .ok_or(Error::msg("Invalid image name"))?
                        + images.len()
                        - 1)
                        % images.len()]
                    .clone();
                }
                _ => unreachable!(),
            }
        }
        if key == Key::Special(ScanCode::RIGHT) {
            let mut data = data.borrow_mut();
            match data.selected {
                0 => {
                    data.station.group = *data
                        .groups
                        .keys()
                        .cycle()
                        .skip_while(|g| **g != data.station.group)
                        .nth(1)
                        .ok_or(Error::msg("Invalid group"))?;
                }
                1 => data.station.row = data.station.row.wrapping_add(1),
                2 => data.station.col = data.station.col.wrapping_add(1),
                3 => {
                    data.station.image = images[(images
                        .iter()
                        .position(|x| x == &data.station.image)
                        .ok_or(Error::msg("Invalid image name"))?
                        + 1)
                        % images.len()]
                    .clone();
                }
                _ => unreachable!(),
            }
        }
        if key == Key::Printable('\r'.try_into().unwrap()) {
            break;
        }
        ui::update_content(&draw_content);
        ui::flush();
    }

    let mem_stats = crate::os::memory::stats();
    let stat = UnitStats {
        ram: mem_stats.used + mem_stats.free + mem_stats.other,
        disk: crate::os::disk::Disk::largest().size(),
        cpu: crate::os::util::get_cpu_model(),
    };

    let msg = TcpRequest::Register(data.borrow().station.clone(), stat);
    let buf = postcard::to_allocvec(&msg)?;
    let stream = TcpStream::connect(server_addr).await?;
    stream.write_u64_le(buf.len() as u64).await?;
    stream.write_all(&buf).await?;
    let len = stream.read_u64_le().await?;
    assert_eq!(len, 0);
    stream.shutdown().await;
    // TODO(virv): this could be better
    stream.force_close().await;

    log::info!("Registration successful! {:?}", data.borrow().station);

    Ok(())
}
